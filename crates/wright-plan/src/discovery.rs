//! Root-aware plan discovery (ADR-0066).
//!
//! Plan roots are ordered from highest to lowest precedence (`plans_dir`,
//! then `extra_plans_dirs` in configured order). Each root is either:
//!
//! - **`scan`** (default, no `repo.toml` or `layout = "scan"`): walked once
//!   at construction. Two `plan.toml` files declaring the same name inside
//!   one scan root are a hard error.
//! - **`sharded-v1`**: never walked for point lookups. A plan named `n` lives
//!   at exactly `<root>/plans/<shard_for(n)>/<n>/plan.toml` and is found with
//!   a single `stat`. The shard tree is walked only when a caller asks for
//!   the full [`Catalog`].
//!
//! A name present in several roots resolves to the highest-precedence root;
//! lower occurrences are recorded as shadowed in the [`Catalog`] so
//! `wright lint` can report them without failing normal builds.
//!
//! Every root may also hold folios at `<root>/folios/<name>.toml`
//! (ADR-0067). They follow the same precedence; the [`Catalog`] lists them.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::error::{Result, WrightError};
use crate::manifest::{PlanManifest, is_valid_name};
use crate::repo::{PLAN_FILE, PlanRoot, RepoLayout, SHARDED_PLANS_DIR};

/// File extension of a folio manifest.
const FOLIO_EXT: &str = "toml";

/// A plan located in one root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    pub name: String,
    pub path: PathBuf,
    /// Index into [`PlanIndex::roots`].
    pub root: usize,
}

/// A folio located in one root's `folios/` directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolioEntry {
    pub name: String,
    pub path: PathBuf,
    /// Index into [`PlanIndex::roots`].
    pub root: usize,
}

/// A structural problem found while enumerating a root. These files are not
/// part of the index: they can never be resolved by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoIssue {
    /// A `plan.toml` under a `sharded-v1` root that is not at the canonical
    /// location for the name it declares.
    Misplaced {
        root: usize,
        path: PathBuf,
        name: String,
        expected: PathBuf,
    },
    /// A `plan.toml` whose name could not be read.
    Unreadable {
        root: usize,
        path: PathBuf,
        reason: String,
    },
    /// An entry in `folios/` that is not a `<valid-name>.toml` file.
    StrayFolio { root: usize, path: PathBuf },
}

/// Fully enumerated view of every root, materialized on demand.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: BTreeMap<String, PlanEntry>,
    shadowed: BTreeMap<String, Vec<PathBuf>>,
    folios: BTreeMap<String, FolioEntry>,
    shadowed_folios: BTreeMap<String, Vec<PathBuf>>,
    issues: Vec<RepoIssue>,
}

impl Catalog {
    /// Active entries, sorted by name.
    pub fn entries(&self) -> impl Iterator<Item = &PlanEntry> {
        self.entries.values()
    }

    pub fn get(&self, name: &str) -> Option<&PlanEntry> {
        self.entries.get(name)
    }

    /// Plan names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Active plan paths, sorted by plan name.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries.values().map(|e| e.path.as_path())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Name → lower-precedence paths hidden by the active entry.
    pub fn shadowed(&self) -> &BTreeMap<String, Vec<PathBuf>> {
        &self.shadowed
    }

    /// Active folios, sorted by name.
    pub fn folios(&self) -> impl Iterator<Item = &FolioEntry> {
        self.folios.values()
    }

    pub fn folio(&self, name: &str) -> Option<&FolioEntry> {
        self.folios.get(name)
    }

    /// Folio name → lower-precedence folio files hidden by the active one.
    pub fn shadowed_folios(&self) -> &BTreeMap<String, Vec<PathBuf>> {
        &self.shadowed_folios
    }

    pub fn issues(&self) -> &[RepoIssue] {
        &self.issues
    }
}

/// Eager index of one `scan` root.
#[derive(Debug, Clone, Default)]
struct ScanIndex {
    entries: HashMap<String, PathBuf>,
    issues: Vec<RepoIssue>,
}

/// Index of plans across ordered roots.
///
/// Point lookups ([`Self::entry_for`], [`Self::path_for`],
/// [`Self::manifest_for`]) are O(1) per root. Bulk views ([`Self::catalog`],
/// [`Self::load_all`]) materialize every root once and cache the result.
/// Parsed manifests are cached by name.
#[derive(Debug, Clone)]
pub struct PlanIndex {
    roots: Vec<PlanRoot>,
    /// Parallel to `roots`: `Some` for scan roots.
    scans: Vec<Option<ScanIndex>>,
    lookups: RefCell<HashMap<String, Option<PlanEntry>>>,
    catalog: OnceCell<Catalog>,
    output_owners: OnceCell<HashMap<String, String>>,
    manifests: RefCell<HashMap<String, PlanManifest>>,
}

impl PlanIndex {
    /// Open the given roots (highest precedence first).
    ///
    /// Loads each root's `repo.toml`, indexes `scan` roots eagerly, and
    /// defers `sharded-v1` roots to lookup time. Repeated roots are opened
    /// once. Missing directories contribute no plans.
    pub fn discover(plan_dirs: &[PathBuf]) -> Result<Self> {
        let mut seen = HashSet::new();
        let mut roots = Vec::new();
        let mut scans = Vec::new();
        for dir in plan_dirs {
            let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            if !seen.insert(key) {
                continue;
            }
            let root = PlanRoot::open(dir.clone())?;
            let scan = match root.layout() {
                RepoLayout::Scan => Some(scan_root(&root, roots.len())?),
                RepoLayout::ShardedV1 => None,
            };
            roots.push(root);
            scans.push(scan);
        }
        Ok(Self {
            roots,
            scans,
            lookups: RefCell::new(HashMap::new()),
            catalog: OnceCell::new(),
            output_owners: OnceCell::new(),
            manifests: RefCell::new(HashMap::new()),
        })
    }

    /// Roots in precedence order.
    pub fn roots(&self) -> &[PlanRoot] {
        &self.roots
    }

    pub fn root(&self, idx: usize) -> &PlanRoot {
        &self.roots[idx]
    }

    /// Locate the active entry for `name` without enumerating any
    /// `sharded-v1` root.
    ///
    /// Fails when the canonical sharded location exists but cannot be read
    /// or declares a different name.
    pub fn entry_for(&self, name: &str) -> Result<Option<PlanEntry>> {
        if let Some(hit) = self.lookups.borrow().get(name) {
            return Ok(hit.clone());
        }
        let found = self.lookup_uncached(name)?;
        self.lookups
            .borrow_mut()
            .insert(name.to_string(), found.clone());
        Ok(found)
    }

    fn lookup_uncached(&self, name: &str) -> Result<Option<PlanEntry>> {
        for (idx, root) in self.roots.iter().enumerate() {
            let path = match &self.scans[idx] {
                Some(scan) => scan.entries.get(name).cloned(),
                None => sharded_lookup(root, name)?,
            };
            if let Some(path) = path {
                return Ok(Some(PlanEntry {
                    name: name.to_string(),
                    path,
                    root: idx,
                }));
            }
        }
        Ok(None)
    }

    /// Filesystem path of the active plan named `name`.
    pub fn path_for(&self, name: &str) -> Result<Option<PathBuf>> {
        Ok(self.entry_for(name)?.map(|e| e.path))
    }

    /// Parse (or return cached) the full manifest of the active plan `name`.
    pub fn manifest_for(&self, name: &str) -> Result<Option<PlanManifest>> {
        if let Some(cached) = self.manifests.borrow().get(name) {
            return Ok(Some(cached.clone()));
        }
        let Some(entry) = self.entry_for(name)? else {
            return Ok(None);
        };
        let manifest = PlanManifest::from_file(&entry.path)?;
        self.manifests
            .borrow_mut()
            .insert(name.to_string(), manifest.clone());
        Ok(Some(manifest))
    }

    /// Enumerate every root (once) and return the full catalog.
    pub fn catalog(&self) -> Result<&Catalog> {
        if let Some(catalog) = self.catalog.get() {
            return Ok(catalog);
        }
        let catalog = self.materialize()?;
        Ok(self.catalog.get_or_init(|| catalog))
    }

    fn materialize(&self) -> Result<Catalog> {
        let mut catalog = Catalog::default();
        for (idx, root) in self.roots.iter().enumerate() {
            let scanned;
            let scan = match &self.scans[idx] {
                Some(scan) => scan,
                None => {
                    scanned = enumerate_sharded(root, idx)?;
                    &scanned
                }
            };
            let mut names: Vec<_> = scan.entries.iter().collect();
            names.sort();
            for (name, path) in names {
                if catalog.entries.contains_key(name) {
                    catalog
                        .shadowed
                        .entry(name.clone())
                        .or_default()
                        .push(path.clone());
                } else {
                    catalog.entries.insert(
                        name.clone(),
                        PlanEntry {
                            name: name.clone(),
                            path: path.clone(),
                            root: idx,
                        },
                    );
                }
            }
            catalog.issues.extend(scan.issues.iter().cloned());

            for (name, path) in enumerate_folios(root, idx, &mut catalog.issues)? {
                if catalog.folios.contains_key(&name) {
                    catalog.shadowed_folios.entry(name).or_default().push(path);
                } else {
                    catalog.folios.insert(
                        name.clone(),
                        FolioEntry {
                            name,
                            path,
                            root: idx,
                        },
                    );
                }
            }
        }
        Ok(catalog)
    }

    /// Resolve a dependency reference to the plan that satisfies it.
    ///
    /// `plan:output` and bare names of an indexed plan resolve to that plan.
    /// A bare name that is no plan but another plan's output resolves to its
    /// owner (ADR-0063); a contested output resolves to the lexicographically
    /// smallest owning plan, matching the build graph. The owner fallback
    /// materializes the catalog once.
    pub fn resolve_dependency(
        &self,
        dep_ref: &wright_model::version::DepRef,
    ) -> Result<Option<PlanEntry>> {
        if let Some(entry) = self.entry_for(dep_ref.plan())? {
            return Ok(Some(entry));
        }
        if dep_ref.output().is_some() {
            return Ok(None);
        }
        let Some(owner) = self.output_owners()?.get(dep_ref.plan()).cloned() else {
            return Ok(None);
        };
        self.entry_for(&owner)
    }

    fn output_owners(&self) -> Result<&HashMap<String, String>> {
        if let Some(owners) = self.output_owners.get() {
            return Ok(owners);
        }
        let mut owners = HashMap::new();
        // `load_all` is sorted by plan name: the first owner wins.
        for (plan, manifest) in self.load_all()? {
            for (output, _) in manifest.output_parts() {
                owners
                    .entry(output.to_string())
                    .or_insert_with(|| plan.clone());
            }
        }
        Ok(self.output_owners.get_or_init(|| owners))
    }

    /// Parse every active plan, sorted by name.
    ///
    /// Plans that fail to parse are skipped with a warning; `wright lint`
    /// reports them as errors.
    pub fn load_all(&self) -> Result<Vec<(String, PlanManifest)>> {
        let catalog = self.catalog()?;
        let mut results = Vec::with_capacity(catalog.len());
        for name in catalog.names() {
            match self.manifest_for(name) {
                Ok(Some(manifest)) => results.push((name.to_string(), manifest)),
                Ok(None) => {}
                Err(e) => tracing::warn!("Skipping plan '{}' during bulk load: {}", name, e),
            }
        }
        Ok(results)
    }
}

/// Walk one scan root, failing on two files that declare the same name.
fn scan_root(root: &PlanRoot, idx: usize) -> Result<ScanIndex> {
    let mut index = ScanIndex::default();
    for path in plan_files(&root.dir)? {
        match extract_name(&path) {
            Ok(name) => {
                if let Some(previous) = index.entries.get(&name) {
                    return Err(WrightError::ValidationError(format!(
                        "duplicate plan name '{name}' in {}: declared by both {} and {}",
                        root.label(),
                        previous.display(),
                        path.display()
                    )));
                }
                index.entries.insert(name, path);
            }
            Err(e) => {
                tracing::warn!("Skipping invalid plan file {}: {}", path.display(), e);
                index.issues.push(RepoIssue::Unreadable {
                    root: idx,
                    path,
                    reason: e.to_string(),
                });
            }
        }
    }
    Ok(index)
}

/// Walk the shard tree of a sharded root. Only files at their canonical
/// location become entries; anything else is a [`RepoIssue::Misplaced`].
fn enumerate_sharded(root: &PlanRoot, idx: usize) -> Result<ScanIndex> {
    let mut index = ScanIndex::default();
    for path in plan_files(&root.dir.join(SHARDED_PLANS_DIR))? {
        match extract_name(&path) {
            Ok(name) => {
                let expected = root.sharded_path(&name);
                if is_valid_name(&name) && path == expected {
                    index.entries.insert(name, path);
                } else {
                    index.issues.push(RepoIssue::Misplaced {
                        root: idx,
                        path,
                        name,
                        expected,
                    });
                }
            }
            Err(e) => index.issues.push(RepoIssue::Unreadable {
                root: idx,
                path,
                reason: e.to_string(),
            }),
        }
    }
    Ok(index)
}

/// `<root>/folios/<name>.toml` files, sorted. Anything else in `folios/` is
/// a [`RepoIssue::StrayFolio`]: the directory holds folios and nothing else.
fn enumerate_folios(
    root: &PlanRoot,
    idx: usize,
    issues: &mut Vec<RepoIssue>,
) -> Result<Vec<(String, PathBuf)>> {
    let dir = root.folios_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(WrightError::context(
                format!("failed to read {}", dir.display()),
                e,
            ));
        }
    };
    let mut folios = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|e| WrightError::context(format!("failed to read {}", dir.display()), e))?;
        let path = entry.path();
        let name = path
            .extension()
            .filter(|ext| *ext == FOLIO_EXT)
            .and_then(|_| path.file_stem())
            .and_then(|stem| stem.to_str())
            .filter(|stem| is_valid_name(stem))
            .map(str::to_string);
        match name {
            Some(name) if path.is_file() => folios.push((name, path)),
            _ => issues.push(RepoIssue::StrayFolio { root: idx, path }),
        }
    }
    folios.sort();
    Ok(folios)
}

/// O(1) lookup in a sharded root: one `stat`, then a name check.
fn sharded_lookup(root: &PlanRoot, name: &str) -> Result<Option<PathBuf>> {
    // Rejecting invalid names first also keeps arbitrary input (`../x`) from
    // being joined into a filesystem path.
    if !is_valid_name(name) {
        return Ok(None);
    }
    let path = root.sharded_path(name);
    if !path.is_file() {
        return Ok(None);
    }
    let declared = extract_name(&path)?;
    if declared != name {
        return Err(WrightError::ValidationError(format!(
            "{}: declares name '{declared}' but its sharded location is for '{name}'",
            path.display()
        )));
    }
    Ok(Some(path))
}

/// Every `plan.toml` under `dir`, sorted. A missing `dir` yields nothing.
/// Hidden entries (`.git`, editor state) are never descended into: they hold
/// no plans, and a repository checkout's object store can be large.
fn plan_files(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    let walker = walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        });
    for entry in walker {
        let entry = entry.map_err(|e| WrightError::IoError(std::io::Error::other(e)))?;
        if entry.file_type().is_file() && entry.file_name() == PLAN_FILE {
            paths.push(entry.into_path());
        }
    }
    paths.sort();
    Ok(paths)
}

/// Read only the `name` field (top-level or `[plan]`) of a `plan.toml`.
fn extract_name(path: &Path) -> Result<String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| WrightError::context(format!("failed to read {}", path.display()), e))?;
    #[derive(serde::Deserialize)]
    struct NameOnly {
        name: Option<String>,
        plan: Option<PlanTable>,
    }
    #[derive(serde::Deserialize)]
    struct PlanTable {
        name: String,
    }
    let partial: NameOnly = toml::from_str(&content).map_err(|e| {
        WrightError::ValidationError(format!("invalid plan.toml '{}': {}", path.display(), e))
    })?;
    partial
        .name
        .or(partial.plan.map(|p| p.name))
        .ok_or_else(|| {
            WrightError::ValidationError(format!(
                "invalid plan.toml '{}': missing field 'name'",
                path.display()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::{REPO_FILE, sharded_plan_path};

    fn plan_toml(name: &str) -> String {
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\nrelease = 1\ndescription = \"demo plan\"\nlicense = \"MIT\"\narch = \"x86_64\"\n"
        )
    }

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn sharded_root(dir: &Path) {
        write(
            &dir.join(REPO_FILE),
            "name = \"official\"\nlayout = \"sharded-v1\"\n",
        );
    }

    fn add_sharded(dir: &Path, name: &str) -> PathBuf {
        let path = sharded_plan_path(dir, name);
        write(&path, &plan_toml(name));
        path
    }

    #[test]
    fn sharded_point_lookup_does_not_walk() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        sharded_root(&root);
        let procps = add_sharded(&root, "procps-ng");
        let r = add_sharded(&root, "r");
        // An unreadable file elsewhere in the tree would fail a walk; point
        // lookups must never see it.
        write(&root.join("plans/zz/broken/plan.toml"), "not = [valid");

        let index = PlanIndex::discover(std::slice::from_ref(&root)).unwrap();
        assert_eq!(index.path_for("procps-ng").unwrap(), Some(procps));
        assert_eq!(index.path_for("r").unwrap(), Some(r));
        assert_eq!(index.path_for("missing").unwrap(), None);
        assert_eq!(index.path_for("../escape").unwrap(), None);
        assert_eq!(index.manifest_for("r").unwrap().unwrap().metadata.name, "r");
        assert!(index.catalog.get().is_none(), "point lookups materialized");
    }

    #[test]
    fn sharded_name_mismatch_is_a_validation_error() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        sharded_root(&root);
        write(&sharded_plan_path(&root, "procps-ng"), &plan_toml("procps"));

        let index = PlanIndex::discover(std::slice::from_ref(&root)).unwrap();
        let err = index.path_for("procps-ng").unwrap_err();
        assert!(matches!(err, WrightError::ValidationError(_)), "{err}");
        assert!(err.to_string().contains("'procps'"), "{err}");
    }

    #[test]
    fn catalog_enumerates_sharded_and_scan_roots() {
        let temp = tempfile::tempdir().unwrap();
        let sharded = temp.path().join("official");
        sharded_root(&sharded);
        add_sharded(&sharded, "go");
        add_sharded(&sharded, "procps-ng");
        let misplaced = sharded.join("plans/xx/zlib/plan.toml");
        write(&misplaced, &plan_toml("zlib"));

        let scan = temp.path().join("local");
        write(&scan.join("net/curl/plan.toml"), &plan_toml("curl"));

        let index = PlanIndex::discover(&[sharded.clone(), scan]).unwrap();
        let catalog = index.catalog().unwrap();
        assert_eq!(
            catalog.names().collect::<Vec<_>>(),
            ["curl", "go", "procps-ng"]
        );
        assert_eq!(
            catalog.issues(),
            [RepoIssue::Misplaced {
                root: 0,
                path: misplaced,
                name: "zlib".into(),
                expected: sharded_plan_path(&sharded, "zlib"),
            }]
        );
        let loaded: Vec<_> = index
            .load_all()
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(loaded, ["curl", "go", "procps-ng"]);
        // Misplaced plans are not resolvable by name either.
        assert_eq!(index.path_for("zlib").unwrap(), None);
    }

    #[test]
    fn duplicate_names_within_one_root_fail_naming_both_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let a = root.join("a/plan.toml");
        let b = root.join("b/plan.toml");
        write(&a, &plan_toml("same"));
        write(&b, &plan_toml("same"));

        let err = PlanIndex::discover(&[root]).unwrap_err();
        assert!(matches!(err, WrightError::ValidationError(_)));
        let msg = err.to_string();
        assert!(msg.contains(&a.display().to_string()), "{msg}");
        assert!(msg.contains(&b.display().to_string()), "{msg}");
    }

    #[test]
    fn earlier_root_wins_and_shadowed_paths_are_recorded() {
        let temp = tempfile::tempdir().unwrap();
        // Name the high-precedence root so it sorts *after* the other one:
        // precedence must come from configuration order, not path order.
        let high = temp.path().join("z-primary");
        let low = temp.path().join("a-extra");
        let high_path = high.join("zlib/plan.toml");
        write(&high_path, &plan_toml("zlib"));
        // Outside the shard tree of a sharded root: never indexed.
        write(&low.join("zlib/plan.toml"), &plan_toml("zlib"));
        sharded_root(&low);
        let low_sharded = add_sharded(&low, "zlib");

        let index = PlanIndex::discover(&[high, low]).unwrap();
        assert_eq!(index.path_for("zlib").unwrap(), Some(high_path.clone()));
        let catalog = index.catalog().unwrap();
        assert_eq!(catalog.get("zlib").unwrap().path, high_path);
        assert_eq!(catalog.shadowed()["zlib"], [low_sharded]);
        assert!(catalog.issues().is_empty());
    }

    #[test]
    fn bare_output_names_resolve_to_their_owning_plan() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let multi = |owner: &str| {
            format!(
                "{}[[output]]\nname = \"{owner}\"\n\n[[output]]\nname = \"libnm\"\ndescription = \"lib\"\ninclude = [\"/usr/lib/**\"]\n",
                plan_toml(owner)
            )
        };
        write(
            &root.join("networkmanager/plan.toml"),
            &multi("networkmanager"),
        );
        write(&root.join("zz-fork/plan.toml"), &multi("zz-fork"));
        write(&root.join("libx/plan.toml"), &plan_toml("libx"));
        let index = PlanIndex::discover(&[root]).unwrap();
        let resolve = |dep: &str| {
            index
                .resolve_dependency(&wright_model::version::parse_dep_ref(dep))
                .unwrap()
                .map(|e| e.name)
        };
        assert_eq!(resolve("libx").as_deref(), Some("libx"));
        assert_eq!(resolve("libnm").as_deref(), Some("networkmanager"));
        assert_eq!(
            resolve("networkmanager:libnm").as_deref(),
            Some("networkmanager")
        );
        assert_eq!(resolve("nope:libnm"), None);
        assert_eq!(resolve("nope"), None);
    }

    #[test]
    fn folios_follow_root_precedence_and_reject_strays() {
        let temp = tempfile::tempdir().unwrap();
        let high = temp.path().join("high");
        let low = temp.path().join("low");
        let folio = |name: &str| format!("[folio]\nname = \"{name}\"\nversion = \"1\"\n");
        write(&high.join("folios/base.toml"), &folio("base"));
        write(&low.join("folios/base.toml"), &folio("base"));
        write(&low.join("folios/desktop.toml"), &folio("desktop"));
        write(&low.join("folios/notes.md"), "stray");
        write(&low.join("folios/Bad.toml"), &folio("Bad"));
        std::fs::create_dir_all(low.join("folios/nested")).unwrap();

        let index = PlanIndex::discover(&[high.clone(), low.clone()]).unwrap();
        let catalog = index.catalog().unwrap();
        let active: Vec<_> = catalog
            .folios()
            .map(|f| (f.name.as_str(), f.root))
            .collect();
        assert_eq!(active, [("base", 0), ("desktop", 1)]);
        assert_eq!(
            catalog.folio("base").unwrap().path,
            high.join("folios/base.toml")
        );
        assert_eq!(
            catalog.shadowed_folios()["base"],
            [low.join("folios/base.toml")]
        );
        let mut strays: Vec<_> = catalog
            .issues()
            .iter()
            .map(|issue| match issue {
                RepoIssue::StrayFolio { path, .. } => path.file_name().unwrap().to_owned(),
                other => panic!("unexpected issue {other:?}"),
            })
            .collect();
        strays.sort();
        assert_eq!(strays, ["Bad.toml", "nested", "notes.md"]);
        // A scan root never mistakes folios for plans.
        assert!(catalog.is_empty());
    }

    #[test]
    fn hidden_directories_are_not_walked() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        write(&root.join("zlib/plan.toml"), &plan_toml("zlib"));
        write(&root.join(".git/zlib/plan.toml"), &plan_toml("zlib"));
        write(&root.join(".cache/curl/plan.toml"), &plan_toml("curl"));
        let index = PlanIndex::discover(std::slice::from_ref(&root)).unwrap();
        let catalog = index.catalog().unwrap();
        assert_eq!(catalog.names().collect::<Vec<_>>(), ["zlib"]);
        assert_eq!(
            index.path_for("zlib").unwrap(),
            Some(root.join("zlib/plan.toml"))
        );
    }

    #[test]
    fn repeated_roots_are_opened_once() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        write(&root.join("x/plan.toml"), &plan_toml("x"));
        let index = PlanIndex::discover(&[root.clone(), root]).unwrap();
        assert_eq!(index.roots().len(), 1);
        assert!(index.catalog().unwrap().shadowed().is_empty());
    }

    #[test]
    fn unreadable_scan_files_are_recorded_not_fatal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        write(&root.join("ok/plan.toml"), &plan_toml("ok"));
        write(&root.join("bad/plan.toml"), "description = \"no name\"");
        let index = PlanIndex::discover(&[root]).unwrap();
        let catalog = index.catalog().unwrap();
        assert_eq!(catalog.len(), 1);
        assert!(matches!(catalog.issues(), [RepoIssue::Unreadable { .. }]));
    }

    #[test]
    fn invalid_repo_descriptor_fails_discovery() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        write(
            &root.join(REPO_FILE),
            "name = \"x\"\n[tiers]\ncore = [\"nonexistent\"]\n",
        );
        assert!(PlanIndex::discover(&[root]).is_err());
    }
}
