//! Background tasks and subagents in the terminal: the state kept from `task_updated`,
//! `subagent_started` and `subagent_completed` events, the notices they show, `/tasks` and
//! `/agents`.

use std::sync::Arc;

use manthan_agent_core::subagent::agent_list;
use manthan_agent_core::{AgentConfig, ThreadHandle};
use manthan_agent_protocol::{
    BackgroundTask, Event, Op, TaskId, TaskKind, TaskStatus, ThreadId, TurnStatus,
};

use super::app::App;
use crate::extensions::Extensions;

/// A subagent run the session started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentView {
    /// Its thread.
    pub thread: ThreadId,
    /// The agent's name.
    pub agent: String,
    /// It runs as a background task.
    pub background: bool,
    /// Still running.
    pub running: bool,
}

/// What the terminal knows of the session's background work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskView {
    /// Every task seen, oldest first, with its latest state.
    pub tasks: Vec<BackgroundTask>,
    /// Subagent runs, oldest first.
    pub subagents: Vec<SubagentView>,
}

impl TaskView {
    /// Tasks still running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Running)
            .count()
    }
}

fn kind(k: TaskKind) -> &'static str {
    match k {
        TaskKind::Shell => "shell",
        TaskKind::Subagent => "subagent",
        TaskKind::Scheduled => "schedule",
        _ => "task",
    }
}

fn status(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Running => "running",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
        TaskStatus::Killed => "stopped",
    }
}

fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default()
        .trim();
    if line.chars().count() > max {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        line.to_owned()
    }
}

/// Applies a task or subagent event.
pub fn on_event(app: &mut App, event: &Event) {
    match event {
        Event::TaskUpdated { task } => {
            let view = &mut app.tasks;
            let known = view.tasks.iter_mut().find(|t| t.id == task.id);
            let changed = if let Some(old) = known {
                let changed = old.status != task.status;
                old.clone_from(task);
                changed
            } else {
                view.tasks.push(task.clone());
                true
            };
            if changed {
                let code = task
                    .exit_code
                    .map(|c| format!(", exit code {c}"))
                    .unwrap_or_default();
                app.notice(format!(
                    "{} task {} {}{code}: {}",
                    kind(task.kind),
                    task.id,
                    status(task.status),
                    first_line(&task.title, 60)
                ));
            }
        }
        Event::SubagentStarted { subagent } => {
            app.tasks.subagents.push(SubagentView {
                thread: subagent.thread_id,
                agent: subagent.agent.clone(),
                background: subagent.background,
                running: true,
            });
            let place = if subagent.background {
                " in the background"
            } else {
                ""
            };
            app.notice(format!(
                "subagent {} started{place} ({})",
                subagent.agent,
                crate::config::model_label(&subagent.model)
            ));
        }
        Event::SubagentCompleted {
            thread_id,
            status,
            summary,
        } => {
            let agent = app
                .tasks
                .subagents
                .iter_mut()
                .find(|s| s.thread == *thread_id)
                .map_or_else(
                    || "subagent".to_owned(),
                    |s| {
                        s.running = false;
                        s.agent.clone()
                    },
                );
            let text = match status {
                TurnStatus::Completed => {
                    format!("subagent {agent} done: {}", first_line(summary, 80))
                }
                TurnStatus::Interrupted | TurnStatus::InProgress => {
                    format!("subagent {agent} stopped")
                }
                TurnStatus::Failed => format!("subagent {agent} failed"),
            };
            app.notice(text);
        }
        _ => {}
    }
}

/// The `/tasks` panel.
#[must_use]
pub fn tasks_panel(view: &TaskView, config: &AgentConfig) -> Vec<String> {
    let on = |b: bool| if b { "on" } else { "off" };
    let mut lines = vec![
        format!(
            "subagents.enabled: {}   background_tasks: {}   scheduled_tasks: {}",
            on(config.subagents.enabled),
            on(config.subagents.background_tasks),
            on(config.subagents.scheduled_tasks)
        ),
        String::new(),
    ];
    if view.tasks.is_empty() {
        lines.push("no background tasks in this session".to_owned());
    } else {
        lines.push(format!(
            "Tasks ({} running of {}):",
            view.running(),
            view.tasks.len()
        ));
        for t in &view.tasks {
            let code = t.exit_code.map(|c| format!(" ({c})")).unwrap_or_default();
            lines.push(format!(
                "  {}  {:<8} {:<13} {}",
                t.id,
                kind(t.kind),
                format!("{}{code}", status(t.status)),
                first_line(&t.title, 60)
            ));
        }
    }
    let running: Vec<&SubagentView> = view.subagents.iter().filter(|s| s.running).collect();
    if !running.is_empty() {
        lines.push(String::new());
        lines.push(format!("Subagents running ({}):", running.len()));
        for s in running {
            let place = if s.background {
                "background"
            } else {
                "in this turn"
            };
            lines.push(format!("  {:<20} {place}", s.agent));
        }
    }
    lines.push(String::new());
    lines.push("/tasks kill <id> stops a running task".to_owned());
    lines
}

/// `/tasks [kill <id>]`.
pub async fn command(
    thread: Option<&Arc<dyn ThreadHandle>>,
    app: &mut App,
    config: &AgentConfig,
    arg: Option<&str>,
) {
    let words: Vec<&str> = arg.unwrap_or_default().split_whitespace().collect();
    match words.as_slice() {
        [] | ["list"] => {
            let lines = tasks_panel(&app.tasks, config);
            app.panel("Background tasks", lines);
        }
        ["kill" | "stop", id] => {
            let Ok(task_id) = id.parse::<TaskId>() else {
                app.error(format!("{id} is not a task id (task_…)"));
                return;
            };
            let Some(thread) = thread else {
                app.error("no session is open");
                return;
            };
            if let Err(e) = thread.submit(Op::KillTask { task_id }).await {
                app.error(e.message);
            }
        }
        _ => app.error("usage: /tasks, or /tasks kill <id>"),
    }
}

/// The `/agents` panel.
#[must_use]
pub fn agents_panel(ext: &Extensions, config: &AgentConfig) -> Vec<String> {
    let mut lines = vec![
        format!(
            "subagents.enabled: {}   max_parallel: {}   max_depth: {}   max_steps: {}",
            if config.subagents.enabled {
                "on"
            } else {
                "off"
            },
            config.subagents.max_parallel,
            config.subagents.max_depth,
            config.subagents.max_steps
        ),
        String::new(),
    ];
    for agent in agent_list(&ext.agents) {
        let source = ext
            .agents
            .iter()
            .find(|a| a.qualified_name() == agent.name)
            .map_or_else(
                || "built in".to_owned(),
                |a| match &a.source {
                    manthan_extensibility::Source::Project => "project".to_owned(),
                    manthan_extensibility::Source::User => "user".to_owned(),
                    manthan_extensibility::Source::Plugin { id } => format!("plugin {id}"),
                    manthan_extensibility::Source::Builtin => "built in".to_owned(),
                },
            );
        lines.push(format!(
            "  {:<20} {:<12} {}",
            agent.name,
            source,
            first_line(&agent.description, 56)
        ));
        let tools = if agent.read_only {
            "reading tools only (plan mode)".to_owned()
        } else {
            agent
                .tools
                .map_or_else(|| "all tools".to_owned(), |t| t.join(", "))
        };
        let model = agent
            .model
            .unwrap_or_else(|| "the session's model".to_owned());
        lines.push(format!("  {:<20} tools: {tools}; model: {model}", ""));
    }
    lines.push(String::new());
    lines.push(
        "Add agents as Markdown files in .manthan/agents/ (project) or ~/.manthan/agents/"
            .to_owned(),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use manthan_agent_protocol::UnixMillis;

    fn task(status: TaskStatus, exit_code: Option<i32>) -> BackgroundTask {
        BackgroundTask {
            id: "task_01kd7jw412e00800000000000k".parse().unwrap(),
            kind: TaskKind::Shell,
            title: "npm run dev".to_owned(),
            status,
            started_at: UnixMillis(1),
            ended_at: None,
            exit_code,
        }
    }

    #[test]
    fn the_panel_lists_tasks_and_running_subagents() {
        let view = TaskView {
            tasks: vec![task(TaskStatus::Completed, Some(0))],
            subagents: vec![SubagentView {
                thread: ThreadId::new_v7(),
                agent: "explorer".to_owned(),
                background: true,
                running: true,
            }],
        };
        let mut config = AgentConfig::default();
        config.subagents.enabled = true;
        let lines = tasks_panel(&view, &config);
        assert_eq!(
            lines[0],
            "subagents.enabled: on   background_tasks: off   scheduled_tasks: off"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("shell    completed (0) npm run dev")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("explorer") && l.contains("background"))
        );
        let empty = tasks_panel(&TaskView::default(), &config);
        assert!(empty.contains(&"no background tasks in this session".to_owned()));
    }

    #[test]
    fn long_titles_are_cut() {
        assert_eq!(first_line("\n  abcdef\nmore", 4), "abc…");
        assert_eq!(first_line("ab", 4), "ab");
    }
}
