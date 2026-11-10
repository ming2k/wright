//! Borderless block panels for transaction previews.
//!
//! Panels deliberately escape the 12-column status channel: they are
//! left-aligned blocks, printed above the live progress row after it has been
//! erased. Column widths are computed from the data so the table stays
//! readable without borders.

use crate::util::display::format_bytes;
use crate::util::term;

/// One row of a transaction preview.
#[derive(Clone, Debug)]
pub struct TransactionRow {
    /// Package identity, e.g. `core/zlib` or `zlib`.
    pub package: String,
    pub old_version: String,
    pub new_version: String,
    /// Human action label, e.g. `source (compile)` or `upgrade`.
    pub action: String,
}

/// Render the transaction preview block.
///
/// `download_bytes` is omitted when `None` (unknown until sources resolve).
/// The interactive confirmation is printed by the install workflow after the
/// panel, so it can keep the cursor on the prompt line.
pub fn format_transaction_summary(
    rows: &[TransactionRow],
    download_bytes: Option<u64>,
    build_targets: usize,
) -> Vec<String> {
    let rows: Vec<TransactionRow> = rows
        .iter()
        .map(|row| TransactionRow {
            package: term::sanitize_single_line(&row.package),
            old_version: term::sanitize_single_line(&row.old_version),
            new_version: term::sanitize_single_line(&row.new_version),
            action: term::sanitize_single_line(&row.action),
        })
        .collect();

    let package_width = rows
        .iter()
        .map(|row| term::visible_width(&row.package))
        .max()
        .unwrap_or(0)
        .max("Packages".len() + format!(" ({})", rows.len()).len());
    let old_width = rows
        .iter()
        .map(|row| term::visible_width(&row.old_version))
        .max()
        .unwrap_or(0)
        .max("Old Version".len());
    let new_width = rows
        .iter()
        .map(|row| term::visible_width(&row.new_version))
        .max()
        .unwrap_or(0)
        .max("New Version".len());

    let mut lines = Vec::new();
    lines.push("   Resolving dependencies...".to_string());
    lines.push(String::new());
    lines.push(format!(
        "{:<header_width$}  {:<old_width$}  {:<new_width$}  {}",
        format!("Packages ({})", rows.len()),
        "Old Version",
        "New Version",
        "Action",
        header_width = package_width + 2,
    ));
    for row in rows {
        lines.push(format!(
            "  {:<package_width$}  {:<old_width$}  {:<new_width$}  {}",
            row.package, row.old_version, row.new_version, row.action,
        ));
    }
    lines.push(String::new());
    if let Some(bytes) = download_bytes {
        lines.push(format!("Total Download Size:  {}", format_bytes(bytes)));
    }
    lines.push(format!(
        "Total Build Targets:  {} package{}",
        build_targets,
        if build_targets == 1 { "" } else { "s" }
    ));
    if term::is_stderr_tty() {
        let width = term::safe_terminal_width();
        lines = lines
            .into_iter()
            .map(|line| term::truncate_visible(&line, width, "..."))
            .collect();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_aligns_columns_and_includes_totals() {
        let rows = vec![
            TransactionRow {
                package: "core/zlib".into(),
                old_version: "1.3.0-1".into(),
                new_version: "1.3.1-1".into(),
                action: "source (compile)".into(),
            },
            TransactionRow {
                package: "extra/openssl".into(),
                old_version: "-".into(),
                new_version: "3.3.2-1".into(),
                action: "source (compile)".into(),
            },
        ];
        let lines = format_transaction_summary(&rows, Some(19_293_798), 2);
        let text = lines.join("\n");
        assert!(text.contains("Packages (2)"), "{text}");
        assert!(text.contains("core/zlib"), "{text}");
        assert!(text.contains("Total Download Size:  18.4 MiB"), "{text}");
        assert!(text.contains("Total Build Targets:  2 packages"), "{text}");
    }
}
