//! Reusable custom clipboard workflows built on ClipMind's offline utilities
//! and optional opt-in AI actions.
//!
//! Safety guarantee:
//! - Copied code is NEVER executed automatically.
//! - Workflow results are always previewed before replacing clipboard contents.

use crate::ai::{self, AiAction, AiRequestConfig};
use crate::models::AiProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowStep {
    TrimWhitespace,
    CleanUrl,
    FormatJson,
    MinifyJson,
    TitleCase,
    QuickSummary,
    AiSummarize,
    AiRewrite,
    AiFixGrammar,
    AiExplainCode,
}

impl WorkflowStep {
    pub const ALL: [WorkflowStep; 10] = [
        WorkflowStep::TrimWhitespace,
        WorkflowStep::CleanUrl,
        WorkflowStep::FormatJson,
        WorkflowStep::MinifyJson,
        WorkflowStep::TitleCase,
        WorkflowStep::QuickSummary,
        WorkflowStep::AiSummarize,
        WorkflowStep::AiRewrite,
        WorkflowStep::AiFixGrammar,
        WorkflowStep::AiExplainCode,
    ];

    pub fn as_db(self) -> &'static str {
        match self {
            WorkflowStep::TrimWhitespace => "trim_whitespace",
            WorkflowStep::CleanUrl => "clean_url",
            WorkflowStep::FormatJson => "format_json",
            WorkflowStep::MinifyJson => "minify_json",
            WorkflowStep::TitleCase => "title_case",
            WorkflowStep::QuickSummary => "quick_summary",
            WorkflowStep::AiSummarize => "ai_summarize",
            WorkflowStep::AiRewrite => "ai_rewrite",
            WorkflowStep::AiFixGrammar => "ai_fix_grammar",
            WorkflowStep::AiExplainCode => "ai_explain_code",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s.trim() {
            "trim_whitespace" => Some(WorkflowStep::TrimWhitespace),
            "clean_url" => Some(WorkflowStep::CleanUrl),
            "format_json" => Some(WorkflowStep::FormatJson),
            "minify_json" => Some(WorkflowStep::MinifyJson),
            "title_case" => Some(WorkflowStep::TitleCase),
            "quick_summary" => Some(WorkflowStep::QuickSummary),
            "ai_summarize" => Some(WorkflowStep::AiSummarize),
            "ai_rewrite" => Some(WorkflowStep::AiRewrite),
            "ai_fix_grammar" => Some(WorkflowStep::AiFixGrammar),
            "ai_explain_code" => Some(WorkflowStep::AiExplainCode),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WorkflowStep::TrimWhitespace => "Trim Whitespace",
            WorkflowStep::CleanUrl => "Clean URL",
            WorkflowStep::FormatJson => "Format JSON",
            WorkflowStep::MinifyJson => "Minify JSON",
            WorkflowStep::TitleCase => "Title Case",
            WorkflowStep::QuickSummary => "Quick Summary (0 MB)",
            WorkflowStep::AiSummarize => "AI: Summarize",
            WorkflowStep::AiRewrite => "AI: Rewrite",
            WorkflowStep::AiFixGrammar => "AI: Fix Grammar",
            WorkflowStep::AiExplainCode => "AI: Explain Code",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Workflow {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub steps: Vec<WorkflowStep>,
}

pub fn encode_steps(steps: &[WorkflowStep]) -> String {
    steps
        .iter()
        .map(|s| s.as_db())
        .collect::<Vec<_>>()
        .join(",")
}

pub fn decode_steps(raw: &str) -> Vec<WorkflowStep> {
    raw.split(',')
        .filter_map(WorkflowStep::from_db)
        .collect()
}

pub fn starter_workflows() -> Vec<(&'static str, Vec<WorkflowStep>)> {
    vec![
        (
            "Clean URL",
            vec![WorkflowStep::TrimWhitespace, WorkflowStep::CleanUrl],
        ),
        (
            "Format JSON",
            vec![WorkflowStep::TrimWhitespace, WorkflowStep::FormatJson],
        ),
        (
            "Clean & Title Case",
            vec![WorkflowStep::TrimWhitespace, WorkflowStep::TitleCase],
        ),
        (
            "Quick Summary",
            vec![WorkflowStep::TrimWhitespace, WorkflowStep::QuickSummary],
        ),
    ]
}

/// Runs a workflow pipeline sequentially on input text, returning the preview output
/// (never mutating the system clipboard directly).
pub fn run_workflow(
    workflow: &Workflow,
    input: &str,
    ai_cfg: Option<&AiRequestConfig>,
) -> Result<String, String> {
    if !workflow.enabled {
        return Err("This workflow is disabled".to_string());
    }
    if workflow.steps.is_empty() {
        return Err("Workflow has no actions configured".to_string());
    }
    let mut current = input.to_string();
    for step in &workflow.steps {
        current = match step {
            WorkflowStep::TrimWhitespace => ai::trim_whitespace(&current),
            WorkflowStep::CleanUrl => ai::clean_url(&current),
            WorkflowStep::FormatJson => ai::format_json(&current)?,
            WorkflowStep::MinifyJson => ai::minify_json(&current)?,
            WorkflowStep::TitleCase => ai::to_title_case(&current),
            WorkflowStep::QuickSummary => ai::quick_summary(&current, 3),
            WorkflowStep::AiSummarize
            | WorkflowStep::AiRewrite
            | WorkflowStep::AiFixGrammar
            | WorkflowStep::AiExplainCode => {
                let cfg = ai_cfg.ok_or_else(|| {
                    "Enable Ollama or an API key in Settings → AI to run AI workflow steps"
                        .to_string()
                })?;
                if cfg.provider == AiProvider::Off {
                    return Err(
                        "Enable Ollama or an API key in Settings → AI to run AI workflow steps"
                            .to_string(),
                    );
                }
                let action = match step {
                    WorkflowStep::AiSummarize => AiAction::Summarize,
                    WorkflowStep::AiRewrite => AiAction::Rewrite,
                    WorkflowStep::AiFixGrammar => AiAction::FixGrammar,
                    WorkflowStep::AiExplainCode => AiAction::ExplainCode,
                    _ => unreachable!(),
                };
                ai::run_ai_action(cfg, action, &current)?
            }
        };
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_decodes_and_runs_offline_workflows() {
        let wf = Workflow {
            id: 1,
            name: "Clean URL".to_string(),
            enabled: true,
            steps: vec![WorkflowStep::TrimWhitespace, WorkflowStep::CleanUrl],
        };
        let encoded = encode_steps(&wf.steps);
        assert_eq!(decode_steps(&encoded), wf.steps);

        let out = run_workflow(&wf, "  https://example.com/page?utm_source=x&id=42  ", None)
            .unwrap();
        assert_eq!(out, "https://example.com/page?id=42");

        let json_wf = Workflow {
            id: 2,
            name: "Format JSON".to_string(),
            enabled: true,
            steps: vec![WorkflowStep::FormatJson],
        };
        let pretty = run_workflow(&json_wf, r#"{"a":1}"#, None).unwrap();
        assert!(pretty.contains('\n'));
    }

    #[test]
    fn ai_step_fails_cleanly_when_disabled() {
        let wf = Workflow {
            id: 3,
            name: "Explain".to_string(),
            enabled: true,
            steps: vec![WorkflowStep::AiExplainCode],
        };
        assert!(run_workflow(&wf, "fn main() {}", None).is_err());
    }
}
