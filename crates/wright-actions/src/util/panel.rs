//! Compact flat transaction preview, binary prompts, and 1-line closing summary (ADR-0068).

use std::path::PathBuf;
use std::time::Duration;

use wright_model::pipeline::{
    CausalOrigin, ExecutionRange, RangeKind, ResolutionGroup, format_version_transition,
};

use crate::util::logging::{
    ANSI_BOLD, ANSI_BOLD_GREEN, ANSI_BOLD_RED, ANSI_DIM, ANSI_DIM_CYAN, ANSI_DIM_GREEN,
    color_enabled, format_record_with, style, style_padded,
};
use crate::util::term;

/// Soft column-alignment cap for `plan` and `version` in preview tables so a
/// single outlier never opens a wide whitespace canyon across normal rows.
const MAX_ALIGN_COL: usize = 24;

/// One plan row in a flat transaction preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolutionRow {
    pub group: ResolutionGroup,
    pub plan: String,
    pub version: String,
    pub range: ExecutionRange,
    pub origin: CausalOrigin,
}

impl ResolutionRow {
    pub fn new(
        group: ResolutionGroup,
        plan: impl Into<String>,
        old_version: Option<&str>,
        new_version: &str,
        range: ExecutionRange,
        origin: CausalOrigin,
    ) -> Self {
        Self {
            group,
            plan: term::sanitize_single_line(&plan.into()),
            version: term::sanitize_single_line(&format_version_transition(
                old_version,
                new_version,
            )),
            range,
            origin,
        }
    }
}

/// Render a flat, zero-indent 4-column transaction preview (ADR-0068):
///
/// `<plan>  <version>  <start..end>  [reason]`
///
/// Rows are ordered Targets -> Dependencies -> Dependents without group headings.
/// Explicit targets render bold; `plan` and `version` padding is soft-capped at
/// [`MAX_ALIGN_COL`] cells.
pub fn format_resolution_report(rows: &[ResolutionRow]) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }

    let mut ordered: Vec<&ResolutionRow> = Vec::with_capacity(rows.len());
    for group in [
        ResolutionGroup::Targets,
        ResolutionGroup::Dependencies,
        ResolutionGroup::Dependents,
    ] {
        ordered.extend(rows.iter().filter(|r| r.group == group));
    }

    let plan_width = ordered
        .iter()
        .map(|row| term::visible_width(&row.plan))
        .max()
        .unwrap_or(0)
        .min(MAX_ALIGN_COL);
    let version_width = ordered
        .iter()
        .map(|row| term::visible_width(&row.version))
        .max()
        .unwrap_or(0)
        .min(MAX_ALIGN_COL);
    let range_width = ordered
        .iter()
        .map(|row| term::visible_width(&row.range.format()))
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(ordered.len());
    for row in ordered {
        let range_text = row.range.format();
        let reason = term::sanitize_single_line(&row.origin.format());
        let plan_pad = " ".repeat(plan_width.saturating_sub(term::visible_width(&row.plan)));
        let ver_pad = " ".repeat(version_width.saturating_sub(term::visible_width(&row.version)));
        let range_pad = " ".repeat(range_width.saturating_sub(term::visible_width(&range_text)));

        let styled_plan = if row.group == ResolutionGroup::Targets {
            style(&row.plan, ANSI_BOLD)
        } else {
            row.plan.clone()
        };
        let styled_range = match row.range.kind() {
            RangeKind::Deploy => style(&range_text, ANSI_DIM_GREEN),
            RangeKind::Resume => style(&range_text, ANSI_DIM_CYAN),
            RangeKind::Build => style(&range_text, ANSI_DIM),
        };

        let mut line = format!(
            "{}{plan_pad}  {}{ver_pad}  {}",
            styled_plan, row.version, styled_range
        );
        if !reason.is_empty() {
            line.push_str(&range_pad);
            line.push_str("  ");
            line.push_str(&style(&reason, ANSI_DIM));
        }
        lines.push(line);
    }

    if term::is_stderr_tty() {
        let width = term::safe_terminal_width();
        lines = lines
            .into_iter()
            .map(|line| term::truncate_ansi(&line, width, "..."))
            .collect();
    }

    lines
}

/// Format a compact plan breakdown phrase: `7 plans (3 build, 2 resume, 2 deploy)` or `1 plan`.
pub fn format_plan_breakdown(rows: &[ResolutionRow]) -> String {
    let total = rows.len();
    let plan_word = if total == 1 { "plan" } else { "plans" };
    if total <= 1 {
        return format!("{total} {plan_word}");
    }

    let mut build = 0usize;
    let mut resume = 0usize;
    let mut deploy = 0usize;
    for row in rows {
        match row.range.kind() {
            RangeKind::Build => build += 1,
            RangeKind::Resume => resume += 1,
            RangeKind::Deploy => deploy += 1,
        }
    }

    let mut parts = Vec::new();
    if build > 0 {
        parts.push(format!("{build} build"));
    }
    if resume > 0 {
        parts.push(format!("{resume} resume"));
    }
    if deploy > 0 {
        parts.push(format!("{deploy} deploy"));
    }

    if parts.is_empty() {
        format!("{total} {plan_word}")
    } else {
        format!("{total} {plan_word} ({})", parts.join(", "))
    }
}

/// Format the flush-left interactive confirmation prompt (ADR-0068).
pub fn format_confirmation_prompt(rows: &[ResolutionRow]) -> String {
    format!("Proceed with {}? [Y/n] ", format_plan_breakdown(rows))
}

/// Format the single-line `--dry-run` summary on the column-12 spine (ADR-0068).
pub fn format_dry_run_summary(rows: &[ResolutionRow]) -> String {
    format_record_with("dry-run", &format_plan_breakdown(rows), color_enabled())
}

/// Render a flat 0-indent removal preview (`<part>  <version>`).
pub fn format_removal_preview(parts: &[(String, String)]) -> Vec<String> {
    if parts.is_empty() {
        return Vec::new();
    }
    let name_width = parts
        .iter()
        .map(|(n, _)| term::visible_width(n))
        .max()
        .unwrap_or(0)
        .min(MAX_ALIGN_COL);

    parts
        .iter()
        .map(|(name, ver)| {
            let clean_name = term::sanitize_single_line(name);
            let clean_ver = term::sanitize_single_line(ver);
            if clean_ver.is_empty() {
                clean_name
            } else {
                let pad = " ".repeat(name_width.saturating_sub(term::visible_width(&clean_name)));
                format!("{clean_name}{pad}  {}", style(&clean_ver, ANSI_DIM))
            }
        })
        .collect()
}

/// Destructive prompts default to "no": Enter cancels.
pub fn format_removal_prompt(total_parts: usize) -> String {
    let part_word = if total_parts == 1 { "part" } else { "parts" };
    format!("Remove {total_parts} {part_word}? [y/N] ")
}

/// One failure index entry printed below the closing `failed` summary when
/// siblings ran after a failure or multiple plans failed (ADR-0068).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureIndexEntry {
    pub plan: String,
    pub summary: String,
    pub log_path: Option<PathBuf>,
}

/// Outcome counters for the closing 1-line `done` / `failed` summary (ADR-0068).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SummaryCounts {
    pub built: usize,
    pub deployed: usize,
    pub inhibited: usize,
    pub failed: usize,
    pub blocked: usize,
}

impl SummaryCounts {
    pub fn format_plans_line(&self) -> String {
        let mut parts = Vec::new();
        if self.built > 0 {
            parts.push(if color_enabled() {
                style(&format!("{} built", self.built), ANSI_BOLD_GREEN)
            } else {
                format!("{} built", self.built)
            });
        }
        if self.failed > 0 {
            parts.push(if color_enabled() {
                style(&format!("{} failed", self.failed), ANSI_BOLD_RED)
            } else {
                format!("{} failed", self.failed)
            });
        }
        if self.deployed > 0 {
            parts.push(format!("{} deployed", self.deployed));
        }
        if self.inhibited > 0 {
            parts.push(if color_enabled() {
                style(&format!("{} inhibited", self.inhibited), ANSI_DIM)
            } else {
                format!("{} inhibited", self.inhibited)
            });
        }
        if self.blocked > 0 {
            parts.push(if color_enabled() {
                style(&format!("{} blocked", self.blocked), ANSI_DIM)
            } else {
                format!("{} blocked", self.blocked)
            });
        }
        if parts.is_empty() {
            "0 built".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// Format elapsed duration for progress and closing summaries (`2m 49s` or `1.4s`).
pub fn format_summary_elapsed(elapsed: Duration) -> String {
    let total_secs = elapsed.as_secs();
    if total_secs >= 60 {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs:02}s")
    } else {
        format!("{:.1}s", elapsed.as_secs_f64())
    }
}

/// Render the closing 1-line `done` / `failed` summary (plus optional 2-space
/// failure index rows when siblings scrolled past a failure) (ADR-0068).
pub fn format_execution_summary(
    counts: SummaryCounts,
    elapsed: Duration,
    warn_count: usize,
    failure_index: &[FailureIndexEntry],
) -> Vec<String> {
    let verb = if counts.failed > 0 { "failed" } else { "done" };
    let warn_suffix = match warn_count {
        0 => String::new(),
        1 => " (1 warning)".to_string(),
        n => format!(" ({n} warnings)"),
    };
    let body = format!(
        "{}{warn_suffix}  {}",
        counts.format_plans_line(),
        style(&format_summary_elapsed(elapsed), ANSI_DIM)
    );

    let mut lines = vec![format_record_with(verb, &body, color_enabled())];

    if !failure_index.is_empty() {
        let key_width = failure_index
            .iter()
            .map(|e| term::visible_width(&e.plan))
            .max()
            .unwrap_or(0)
            .clamp(8, MAX_ALIGN_COL);
        for entry in failure_index {
            let detail = match &entry.log_path {
                Some(path) => format!("{} ({})", entry.summary, path.display()),
                None => entry.summary.clone(),
            };
            lines.push(format!(
                "  {}  {}",
                style_padded(&entry.plan, key_width, ANSI_BOLD_RED),
                detail
            ));
        }
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use wright_model::pipeline::DepKind;

    #[test]
    fn resolution_report_renders_flat_four_column_rows() {
        let rows = vec![
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "curl",
                Some("8.9.1"),
                "8.10.0",
                ExecutionRange::deploy_only(),
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "ripgrep",
                None,
                "14.1.1",
                ExecutionRange::full_install(),
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependencies,
                "openssl",
                Some("3.3.1"),
                "3.3.2",
                ExecutionRange::resume_install("compile"),
                CausalOrigin::Dependency {
                    kind: DepKind::Link,
                    direct_parent: "curl".into(),
                    target: Some("curl".into()),
                },
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependencies,
                "perl",
                None,
                "5.40.0",
                ExecutionRange::full_install(),
                CausalOrigin::Dependency {
                    kind: DepKind::Build,
                    direct_parent: "c-ares".into(),
                    target: Some("curl".into()),
                },
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependents,
                "git",
                Some("2.46.0"),
                "2.46.0",
                ExecutionRange::full_install(),
                CausalOrigin::Links {
                    direct_upstream: "curl".into(),
                    trigger: Some("curl".into()),
                },
            ),
        ];

        let plain: Vec<String> = format_resolution_report(&rows)
            .iter()
            .map(|l| term::strip_ansi(l))
            .collect();

        assert_eq!(plain.len(), 5);
        assert_eq!(plain[0], "curl     8.9.1 -> 8.10.0  deploy");
        assert_eq!(plain[1], "ripgrep  14.1.1           fetch..deploy");
        assert_eq!(
            plain[2],
            "openssl  3.3.1 -> 3.3.2   compile..deploy  link dep of curl"
        );
        assert_eq!(
            plain[3],
            "perl     5.40.0           fetch..deploy    build dep of c-ares (for curl)"
        );
        assert_eq!(
            plain[4],
            "git      2.46.0           fetch..deploy    links curl"
        );
    }

    #[test]
    fn confirmation_prompt_counts_build_resume_deploy_without_waves() {
        let one = vec![ResolutionRow::new(
            ResolutionGroup::Targets,
            "hello",
            None,
            "1.0.0",
            ExecutionRange::full_install(),
            CausalOrigin::Target,
        )];
        assert_eq!(format_confirmation_prompt(&one), "Proceed with 1 plan? [Y/n] ");

        let many = vec![
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "a",
                None,
                "1.0",
                ExecutionRange::full_install(),
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "b",
                None,
                "1.0",
                ExecutionRange::resume_install("compile"),
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "c",
                None,
                "1.0",
                ExecutionRange::deploy_only(),
                CausalOrigin::Target,
            ),
        ];
        assert_eq!(
            format_confirmation_prompt(&many),
            "Proceed with 3 plans (1 build, 1 resume, 1 deploy)? [Y/n] "
        );
    }

    #[test]
    fn removal_prompt_defaults_to_no() {
        assert_eq!(format_removal_prompt(2), "Remove 2 parts? [y/N] ");
    }

    #[test]
    fn execution_summary_formats_single_closing_line_and_optional_failure_index() {
        let counts = SummaryCounts {
            built: 4,
            deployed: 2,
            inhibited: 1,
            failed: 0,
            blocked: 0,
        };
        let lines = format_execution_summary(counts, Duration::from_secs(169), 0, &[]);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(plain, vec!["done        4 built, 2 deployed, 1 inhibited  2m 49s"]);

        let fail_counts = SummaryCounts {
            built: 2,
            deployed: 1,
            inhibited: 0,
            failed: 1,
            blocked: 3,
        };
        let fail_lines = format_execution_summary(
            fail_counts,
            Duration::from_secs(84),
            0,
            &[FailureIndexEntry {
                plan: "nghttp2".into(),
                summary: "compile exited with code 2".into(),
                log_path: Some(PathBuf::from("/var/log/compile.log")),
            }],
        );
        let fail_plain: Vec<String> = fail_lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(
            fail_plain[0],
            "failed      2 built, 1 failed, 1 deployed, 3 blocked  1m 24s"
        );
        assert_eq!(
            fail_plain[1],
            "  nghttp2   compile exited with code 2 (/var/log/compile.log)"
        );
    }
}
