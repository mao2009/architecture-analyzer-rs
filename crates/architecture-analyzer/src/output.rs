//! Human-readable and JSON diagnostic output.

use crate::diagnostic::{Diagnostic, Severity};

/// Render diagnostics for terminal output (deterministic order expected).
pub fn render_human(diagnostics: &[Diagnostic]) -> String {
    if diagnostics.is_empty() {
        return "Architecture check passed: no violations.\n".to_string();
    }
    let mut out = String::new();
    for diagnostic in diagnostics {
        let level = match diagnostic.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        let location = match (&diagnostic.file, diagnostic.line, diagnostic.column) {
            (Some(file), Some(line), Some(column)) => format!("{file}:{line}:{column}"),
            (Some(file), Some(line), _) => format!("{file}:{line}"),
            (Some(file), _, _) => file.clone(),
            _ => diagnostic.package.clone().unwrap_or_default(),
        };
        out.push_str(&format!(
            "{level}[{}] {location}: {}\n",
            diagnostic.rule_id, diagnostic.message
        ));
        if let Some(hint) = &diagnostic.hint {
            out.push_str(&format!("  hint: {hint}\n"));
        }
    }
    out.push_str(&format!("{} finding(s).\n", diagnostics.len()));
    out
}

/// Render diagnostics as stable, pretty JSON.
pub fn render_json(diagnostics: &[Diagnostic]) -> String {
    serde_json::to_string_pretty(diagnostics).unwrap_or_else(|_| "[]".to_string())
}
