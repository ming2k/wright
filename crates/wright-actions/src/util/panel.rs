//! Structured resolution preview and execution summary formatting (ADR-0061).
//!
//! Renders the `Resolving dependencies` causal table (`Targets`, `Dependencies`,
//! `Dependents`), the interactive confirmation prompt, and the final `Summary`
//! block using pure 0/2/4-space indentation without decorative borders or icons.

use std::time::Duration;

use wright_model::pipeline::{
    CausalOrigin, InstallRoute, ResolutionGroup, format_version_transition,
};

use crate::util::logging::{
    ANSI_BOLD, ANSI_BOLD_GREEN, ANSI_BOLD_RED, ANSI_DIM, ANSI_DIM_GREEN, color_enabled, style,
    style_padded,
};
use crate::util::term;

/// One plan row in the `Resolving dependencies` report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolutionRow {
    pub group: ResolutionGroup,
    pub plan: String,
    pub version: String,
    pub route: InstallRoute,
    pub origin: CausalOrigin,
}

impl ResolutionRow {
    pub fn new(
        group: ResolutionGroup,
        plan: impl Into<String>,
        old_version: Option<&str>,
        new_version: &str,
        route: InstallRoute,
        origin: CausalOrigin,
    ) -> Self {
        Self {
            group,
            plan: term::sanitize_single_line(&plan.into()),
            version: term::sanitize_single_line(&format_version_transition(
                old_version,
                new_version,
            )),
            route,
            origin,
        }
    }
}

/// Render the `Resolving dependencies` section (Stage 1 of ADR-0061).
///
/// Empty subgroups (`Targets`, `Dependencies`, `Dependents`) are omitted.
/// Columns are dynamically aligned across all groups so `plan`, `version`,
/// `route`, and `reason` share a unified vertical grid. The `route` column
/// (ADR-0062) tells the operator whether the plan will be restored from a
/// cached part or built from source before they answer the confirmation prompt.
pub fn format_resolution_report(rows: &[ResolutionRow], verbose: bool) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }

    let plan_width = rows
        .iter()
        .map(|row| term::visible_width(&row.plan))
        .max()
        .unwrap_or(0);
    let version_width = rows
        .iter()
        .map(|row| term::visible_width(&row.version))
        .max()
        .unwrap_or(0);
    let route_width = rows
        .iter()
        .map(|row| row.route.label().len())
        .max()
        .unwrap_or(0);

    let mut lines = Vec::new();
    lines.push(style("Resolving dependencies", ANSI_BOLD));

    let groups = [
        ResolutionGroup::Targets,
        ResolutionGroup::Dependencies,
        ResolutionGroup::Dependents,
    ];

    for group in groups {
        let group_rows: Vec<&ResolutionRow> = rows.iter().filter(|r| r.group == group).collect();
        if group_rows.is_empty() {
            continue;
        }
        lines.push(format!("  {}", style(group.label(), ANSI_DIM)));
        for row in group_rows {
            let reason = term::sanitize_single_line(&row.origin.format(verbose));
            let plan_pad = " ".repeat(plan_width.saturating_sub(term::visible_width(&row.plan)));
            let ver_pad =
                " ".repeat(version_width.saturating_sub(term::visible_width(&row.version)));
            let route_pad = " ".repeat(route_width.saturating_sub(row.route.label().len()));
            let styled_plan = if group == ResolutionGroup::Targets {
                style(&row.plan, ANSI_BOLD)
            } else {
                row.plan.clone()
            };
            let styled_route = match row.route {
                InstallRoute::Cached => style(row.route.label(), ANSI_DIM_GREEN),
                InstallRoute::Source => style(row.route.label(), ANSI_DIM),
            };
            let mut line = format!(
                "    {}{plan_pad}  {}{ver_pad}  {}",
                styled_plan, row.version, styled_route
            );
            if !reason.is_empty() {
                line.push_str(&route_pad);
                line.push_str("  ");
                line.push_str(&style(&reason, ANSI_DIM));
            }
            lines.push(line);
        }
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

/// Format the interactive confirmation prompt at 0-space indent (ADR-0061).
pub fn format_confirmation_prompt(total_plans: usize, total_waves: usize) -> String {
    let plan_word = if total_plans == 1 { "plan" } else { "plans" };
    if total_waves <= 1 {
        format!("Proceed with {total_plans} {plan_word}? [Y/n] ")
    } else {
        format!("Proceed with {total_plans} {plan_word} across {total_waves} waves? [Y/n] ")
    }
}

/// Destructive prompts default to "no": Enter cancels.
pub fn format_removal_prompt(total_parts: usize) -> String {
    let part_word = if total_parts == 1 { "part" } else { "parts" };
    format!("Remove {total_parts} {part_word}? [y/N] ")
}

/// Outcome counters for the Stage 3 `Summary` section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SummaryCounts {
    pub built: usize,
    pub restored: usize,
    pub rebuilt: usize,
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
        if self.restored > 0 {
            parts.push(format!("{} restored", self.restored));
        }
        if self.rebuilt > 0 {
            parts.push(format!("{} rebuilt", self.rebuilt));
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

/// Format elapsed duration for `Summary` (`02m 49s` or `1.4s`).
pub fn format_summary_elapsed(elapsed: Duration) -> String {
    let total_secs = elapsed.as_secs();
    if total_secs >= 60 {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins:02}m {secs:02}s")
    } else {
        format!("{:.1}s", elapsed.as_secs_f64())
    }
}

/// Render the Stage 3 `Summary` section (ADR-0061).
pub fn format_execution_summary(counts: SummaryCounts, elapsed: Duration) -> Vec<String> {
    vec![
        style("Summary", ANSI_BOLD),
        format!(
            "  {}  {}",
            style_padded("plans", 12, ANSI_DIM),
            counts.format_plans_line()
        ),
        format!(
            "  {}  {}",
            style_padded("elapsed", 12, ANSI_DIM),
            format_summary_elapsed(elapsed)
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_report_groups_and_elides_cleanly() {
        let rows = vec![
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "curl",
                Some("8.9.1"),
                "8.10.0",
                InstallRoute::Source,
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "ripgrep",
                None,
                "14.1.1",
                InstallRoute::Cached,
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependencies,
                "openssl",
                Some("3.3.1"),
                "3.3.2",
                InstallRoute::Source,
                CausalOrigin::DependencyChain(vec!["curl".into()]),
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependencies,
                "perl",
                None,
                "5.40.0",
                InstallRoute::Source,
                CausalOrigin::DependencyChain(vec![
                    "curl".into(),
                    "openssl".into(),
                    "c-ares".into(),
                ]),
            ),
            ResolutionRow::new(
                ResolutionGroup::Dependents,
                "git",
                Some("2.46.0"),
                "2.46.0",
                InstallRoute::Source,
                CausalOrigin::LinksChain(vec!["curl".into()]),
            ),
        ];

        let lines = format_resolution_report(&rows, false);
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        let joined = plain.join("\n");

        assert!(joined.starts_with("Resolving dependencies\n  Targets\n"));
        assert!(joined.contains("    curl     8.9.1 -> 8.10.0  source\n"));
        assert!(joined.contains("    ripgrep  14.1.1           cached\n"));
        assert!(joined.contains("  Dependencies\n"));
        assert!(joined.contains("    openssl  3.3.1 -> 3.3.2   source  from curl\n"));
        assert!(
            joined.contains("    perl     5.40.0           source  from curl -> .. -> c-ares\n")
        );
        assert!(joined.contains("  Dependents\n"));
        assert!(joined.contains("    git      2.46.0           source  links curl"));
        assert!(!joined.contains("none ->"));
    }

    #[test]
    fn route_column_reports_cached_and_source_routes() {
        let rows = vec![
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "cached-plan",
                None,
                "1.0.0-1",
                InstallRoute::Cached,
                CausalOrigin::Target,
            ),
            ResolutionRow::new(
                ResolutionGroup::Targets,
                "built-plan",
                None,
                "1.0.0-1",
                InstallRoute::Source,
                CausalOrigin::Target,
            ),
        ];

        let plain: Vec<String> = format_resolution_report(&rows, false)
            .iter()
            .map(|line| term::strip_ansi(line))
            .collect();
        assert_eq!(
            plain,
            vec![
                "Resolving dependencies",
                "  Targets",
                "    cached-plan  1.0.0-1  cached",
                "    built-plan   1.0.0-1  source",
            ]
        );
    }

    #[test]
    fn confirmation_prompt_adapts_to_wave_count() {
        assert_eq!(
            format_confirmation_prompt(1, 1),
            "Proceed with 1 plan? [Y/n] "
        );
        assert_eq!(
            format_confirmation_prompt(7, 3),
            "Proceed with 7 plans across 3 waves? [Y/n] "
        );
    }

    #[test]
    fn removal_prompt_defaults_to_no() {
        assert_eq!(format_removal_prompt(2), "Remove 2 parts? [y/N] ");
    }

    #[test]
    fn execution_summary_formats_counts_and_elapsed() {
        let counts = SummaryCounts {
            built: 4,
            restored: 1,
            rebuilt: 1,
            inhibited: 1,
            failed: 0,
            blocked: 0,
        };
        let lines = format_execution_summary(counts, Duration::from_secs(169));
        let plain: Vec<String> = lines.iter().map(|l| term::strip_ansi(l)).collect();
        assert_eq!(plain[0], "Summary");
        assert_eq!(
            plain[1],
            "  plans         4 built, 1 restored, 1 rebuilt, 1 inhibited"
        );
        assert_eq!(plain[2], "  elapsed       02m 49s");
    }
}
