//! Skills, custom slash commands and the output style in the loop
//! (`docs/specs/agent-extensions.md` § Skills, § Slash commands, § Output styles).
//!
//! - The system prompt lists the skills (within `[skills]` budgets) and carries the output
//!   style's instructions. The `skill` tool loads a skill's body when the model uses it.
//! - A user message starting with `/<name>` of a custom command is expanded before the model
//!   sees it: arguments, `@path` mentions, `` !`cmd` `` lines (each through the permission
//!   check like a `bash` call), and the command's `model` and `allowed-tools` for that turn.
//! - `allowed-tools` of a skill or command become session allow rules until the turn ends
//!   (they never pass a deny rule: the engine checks denies first).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{
    ApprovalDecision, ModelRef, PermissionTarget, ThreadId, ToolCall, ToolCallId, ToolKind,
    ToolOutput, UserContent, UserInput,
};
use manthan_extensibility::commands::{self, Segment, SlashCommand};
use manthan_extensibility::skills::{self as ext_skills, Skill};
use manthan_extensibility::styles::OutputStyle;
use manthan_permissions::{PermissionEngine, PermissionRequest, Rule, RuleEffect, RuleSource};
use manthan_tools::{Tool, ToolContext, ToolError};
use tokio_util::sync::CancellationToken;

use crate::CoreAgent;
use crate::setup::ToolCatalog;
use crate::thread::{Inner, Shared, ThreadState};
use crate::turn::{self, Prepared, TurnCtx};

/// The skills, custom commands and output style a session uses (found by the client with
/// `manthan_extensibility::{skills, commands, styles}::discover`).
#[derive(Debug, Clone, Default)]
pub struct SkillSet {
    /// Skills, in precedence order.
    pub skills: Vec<Skill>,
    /// Custom slash commands.
    pub commands: Vec<SlashCommand>,
    /// The output style (`outputStyle`); `None` or one with an empty prompt changes nothing.
    pub style: Option<OutputStyle>,
    /// Every output style a thread may switch to with `Op::SetOutputStyle`.
    pub styles: Vec<OutputStyle>,
}

impl CoreAgent {
    /// Uses `set`: the skill listing and the `skill` tool (with `[skills] enabled`), custom
    /// commands (with `[commands] enabled`) and the output style.
    #[must_use]
    pub fn with_skills(self, set: SkillSet) -> Self {
        let mut shared = Shared::clone(&self.shared);
        let config = &shared.deps.config;
        let rules = Arc::new(TurnRules::new(Arc::clone(&shared.deps.permissions)));
        let mut tools: Vec<Arc<dyn Tool>> = shared
            .catalog
            .tools
            .iter()
            .filter(|t| t.name() != SKILL_TOOL)
            .cloned()
            .collect();
        if config.skills.enabled
            && (!set.skills.is_empty() || invocable(&set.commands).next().is_some())
        {
            tools.push(Arc::new(SkillTool {
                skills: set.skills.clone(),
                commands: set.commands.clone(),
                rules: Arc::clone(&rules),
            }));
        }
        shared.catalog = ToolCatalog::new(tools);
        shared.skills = Arc::new(Skills { set, rules });
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// What the engine keeps of a [`SkillSet`].
pub(crate) struct Skills {
    set: SkillSet,
    rules: Arc<TurnRules>,
}

impl Default for Skills {
    fn default() -> Self {
        Self {
            set: SkillSet::default(),
            rules: Arc::new(TurnRules::default()),
        }
    }
}

/// The system prompt with the session's output style and the skill listing.
pub(crate) fn system_prompt(shared: &Shared, base: String) -> String {
    system_prompt_with(shared, base, shared.skills.set.style.as_ref())
}

/// The output style named `name` among those the session knows (`default`: none).
pub(crate) fn find_style(shared: &Shared, name: &str) -> Option<OutputStyle> {
    let set = &shared.skills.set;
    manthan_extensibility::styles::find(&set.styles, name)
        .or_else(|| set.style.as_ref().filter(|s| s.name == name))
        .cloned()
        .or_else(|| {
            manthan_extensibility::styles::find(&manthan_extensibility::styles::builtin(), name)
                .cloned()
        })
}

/// The system prompt with `style` and the skill listing.
pub(crate) fn system_prompt_with(
    shared: &Shared,
    base: String,
    style: Option<&OutputStyle>,
) -> String {
    let mut prompt = base;
    let set = &shared.skills.set;
    if let Some(style) = style
        && !style.prompt.trim().is_empty()
    {
        let _ = write!(
            prompt,
            "\n\n# Output style: {}\n\n{}\n",
            style.name,
            style.prompt.trim()
        );
    }
    let config = &shared.deps.config.skills;
    if config.enabled && shared.catalog.get(SKILL_TOOL).is_some() {
        let listing =
            ext_skills::listing(&set.skills, config.max_listed, config.max_description_chars);
        if !listing.is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(&listing);
            prompt.push_str(
                "\nWhen a task matches a skill, call the `skill` tool with its name first and follow what it returns.\n",
            );
        }
    }
    prompt
}

/// Commands the model may use through the `skill` tool.
fn invocable(commands: &[SlashCommand]) -> impl Iterator<Item = &SlashCommand> {
    commands
        .iter()
        .filter(|c| c.meta.disable_model_invocation != Some(true))
}

/// Session allow rules that last until the end of the turn, per thread.
pub(crate) struct TurnRules {
    engine: Option<Arc<dyn PermissionEngine>>,
    added: Mutex<HashMap<ThreadId, Vec<String>>>,
}

impl Default for TurnRules {
    fn default() -> Self {
        Self {
            engine: None,
            added: Mutex::new(HashMap::new()),
        }
    }
}

impl TurnRules {
    fn new(engine: Arc<dyn PermissionEngine>) -> Self {
        Self {
            engine: Some(engine),
            added: Mutex::new(HashMap::new()),
        }
    }

    /// Adds `rules` for `thread` until its turn ends. Returns the ones the engine refused.
    fn allow(
        &self,
        thread: ThreadId,
        project_root: &std::path::Path,
        rules: &[String],
    ) -> Vec<String> {
        let Some(engine) = &self.engine else {
            return Vec::new();
        };
        let existing = engine.rules();
        let mut refused = Vec::new();
        let mut added = self.added.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = added.entry(thread).or_default();
        for rule in rules {
            let present = existing.iter().any(|r| {
                r.pattern == *rule
                    && r.effect == RuleEffect::Allow
                    && r.source == RuleSource::Session
            });
            if present || mine.contains(rule) {
                continue;
            }
            let request = PermissionRequest {
                tool: SKILL_TOOL.to_owned(),
                kind: ToolKind::Internal,
                target: PermissionTarget::None,
                input: serde_json::json!({}),
                project_root: project_root.to_owned(),
            };
            let decision = ApprovalDecision::AllowSession { rule: rule.clone() };
            match engine.record(&request, &decision) {
                Ok(()) => mine.push(rule.clone()),
                Err(e) => refused.push(format!("{rule}: {e}")),
            }
        }
        refused
    }

    /// Removes what [`Self::allow`] added for `thread`.
    fn end(&self, thread: ThreadId) {
        let Some(engine) = &self.engine else {
            return;
        };
        let rules = self
            .added
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&thread)
            .unwrap_or_default();
        for pattern in rules {
            let _ = engine.remove_rule(&Rule {
                pattern,
                effect: RuleEffect::Allow,
                source: RuleSource::Session,
            });
        }
    }
}

/// Allows `rules` for the rest of the running turn.
pub(crate) fn allow_for_turn(inner: &Inner, rules: &[String]) {
    if rules.is_empty() {
        return;
    }
    for refused in inner
        .shared
        .skills
        .rules
        .allow(inner.id, &inner.project_root, rules)
    {
        inner.warn(format!("an allowed-tools rule was not added: {refused}"));
    }
}

/// The turn ended: rules from skills and commands are removed.
pub(crate) fn turn_ended(inner: &Inner) {
    inner.shared.skills.rules.end(inner.id);
}

const SKILL_TOOL: &str = "skill";

/// The `skill` tool: loads a skill's instructions (or a model-usable custom command).
struct SkillTool {
    skills: Vec<Skill>,
    commands: Vec<SlashCommand>,
    rules: Arc<TurnRules>,
}

impl SkillTool {
    fn names(&self) -> String {
        self.skills
            .iter()
            .map(Skill::qualified_name)
            .chain(invocable(&self.commands).map(|c| format!("/{}", c.qualified_name())))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        SKILL_TOOL
    }

    fn description(&self) -> &'static str {
        "Loads a skill: its instructions and the folder its bundled files are in. Use it when a \
         task matches a listed skill, before doing the task. A custom slash command can be used \
         the same way, by its name with a leading `/`."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "The skill's name as listed (or `/command`)."},
                "arguments": {"type": "string", "description": "Arguments, for a command."}
            },
            "required": ["name"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let Some(name) = input.get("name").and_then(serde_json::Value::as_str) else {
            return Err(ToolError::InvalidInput(
                "`name` (a string) is required".to_owned(),
            ));
        };
        let name = name.trim();
        if let Some(command) = name.strip_prefix('/') {
            let Some(cmd) = invocable(&self.commands).find(|c| c.qualified_name() == command)
            else {
                return Err(ToolError::InvalidInput(format!(
                    "no command named /{command}; available: {}",
                    self.names()
                )));
            };
            let arguments = input
                .get("arguments")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            self.rules
                .allow(ctx.thread_id, &ctx.project_root, &cmd.meta.allowed_tools);
            return Ok(ToolOutput {
                content: cmd.expand(arguments),
                is_error: false,
                truncation: None,
                images: Vec::new(),
            });
        }
        let Some(skill) = self.skills.iter().find(|s| s.qualified_name() == name) else {
            return Err(ToolError::InvalidInput(format!(
                "no skill named {name}; available: {}",
                self.names()
            )));
        };
        let body = skill
            .load_body()
            .map_err(|e| ToolError::Internal(e.to_string()))?;
        let refused = self
            .rules
            .allow(ctx.thread_id, &ctx.project_root, &skill.meta.allowed_tools);
        let mut content = format!(
            "<skill name=\"{}\" folder=\"{}\">\n{body}\n</skill>",
            skill.qualified_name(),
            skill.dir.display()
        );
        if !refused.is_empty() {
            let _ = write!(
                content,
                "\n\nThese allowed-tools rules of the skill were not added: {}",
                refused.join("; ")
            );
        }
        Ok(ToolOutput {
            content,
            is_error: false,
            truncation: None,
            images: Vec::new(),
        })
    }
}

/// What becomes of a user message before it is recorded.
pub(crate) enum Prompt {
    /// Record and answer this.
    Send(UserInput),
    /// A hook dropped it.
    Dropped,
    /// Interrupted while a command's line waited for approval.
    Interrupted,
}

/// Runs `UserPromptSubmit` hooks and expands a custom slash command.
pub(crate) async fn before_prompt(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &mut TurnCtx,
    user: UserInput,
    cancel: &CancellationToken,
) -> Result<Prompt, manthan_agent_protocol::AgentError> {
    if let Err(reason) = crate::hooks::prompt(inner, state, &user).await {
        inner.warn(format!("a hook blocked this message: {reason}"));
        return Ok(Prompt::Dropped);
    }
    if !inner.deps().config.commands.enabled {
        return Ok(Prompt::Send(user));
    }
    let Some((cmd, arguments, rest)) = find_command(&inner.shared.skills.set.commands, &user)
    else {
        return Ok(Prompt::Send(user));
    };
    let mut text = cmd.expand(&arguments);
    if inner.deps().config.commands.shell_expansion {
        let mut outputs = Vec::new();
        for (n, (line, command)) in commands::shell_lines(&text).into_iter().enumerate() {
            match run_line(inner, state, turn, n, &command, cancel).await? {
                Some(output) => outputs.push((line, output)),
                None => return Ok(Prompt::Interrupted),
            }
        }
        text = commands::replace_lines(&text, &outputs);
    }
    if let Some(model) = &cmd.meta.model {
        match model.split_once('/') {
            Some((provider, id)) if inner.deps().providers.contains_key(provider) && !id.is_empty() => {
                turn.model = ModelRef {
                    provider: provider.to_owned(),
                    model: id.to_owned(),
                };
            }
            _ => inner.warn(format!(
                "/{}: model {model:?} is not <provider>/<model> of a configured provider; using the current model",
                cmd.qualified_name()
            )),
        }
    }
    allow_for_turn(inner, &cmd.meta.allowed_tools);
    let mut content = Vec::new();
    for segment in commands::segments(&text) {
        match segment {
            Segment::Text(text) => content.push(UserContent::Text { text }),
            Segment::Mention(path) => {
                let full = inner.cwd.join(&path);
                if full.exists() {
                    content.push(UserContent::Mention { path: path.into() });
                } else {
                    content.push(UserContent::Text {
                        text: format!("@{path}"),
                    });
                }
            }
        }
    }
    content.extend(rest);
    Ok(Prompt::Send(UserInput { content }))
}

/// The custom command a message starts with, its arguments, and the message's other parts.
fn find_command<'a>(
    commands: &'a [SlashCommand],
    user: &UserInput,
) -> Option<(&'a SlashCommand, String, Vec<UserContent>)> {
    let (first, rest) = user.content.split_first()?;
    let UserContent::Text { text } = first else {
        return None;
    };
    let typed = text.trim_start().strip_prefix('/')?;
    let (name, arguments) = typed
        .split_once(char::is_whitespace)
        .map_or((typed, ""), |(n, a)| (n, a));
    let cmd = commands.iter().find(|c| c.qualified_name() == name)?;
    Some((cmd, arguments.trim().to_owned(), rest.to_vec()))
}

/// Runs one `` !`cmd` `` line as a `bash` call, through the hooks and the permission check.
/// `None`: interrupted.
async fn run_line(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    n: usize,
    command: &str,
    cancel: &CancellationToken,
) -> Result<Option<String>, manthan_agent_protocol::AgentError> {
    let call = ToolCall {
        call_id: ToolCallId(format!("command_line_{}_{n}", turn.id)),
        tool: "bash".to_owned(),
        input: serde_json::json!({ "command": command }),
    };
    Ok(Some(
        match turn::prepare(inner, state, turn, &call, cancel).await? {
            Prepared::Run { tool, input, .. } => {
                let ctx = turn::context_for(inner, state, &call.call_id, cancel);
                match tool.run(input, ctx).await {
                    Ok(output) => output.content.trim_end().to_owned(),
                    Err(e) => format!("(`{command}` failed: {e})"),
                }
            }
            Prepared::Answer(output) => format!("(`{command}` did not run: {})", output.content),
            Prepared::Interrupted => return Ok(None),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str) -> SlashCommand {
        SlashCommand::parse(
            "Do $ARGUMENTS",
            std::path::Path::new(&format!("{name}.md")),
            format!("/p/{name}.md").into(),
            manthan_extensibility::Source::Project,
        )
        .unwrap()
    }

    fn text(t: &str) -> UserInput {
        UserInput {
            content: vec![UserContent::Text { text: t.to_owned() }],
        }
    }

    #[test]
    fn commands_are_found_by_their_first_word() {
        let commands = vec![command("review"), command("fix")];
        let (cmd, args, rest) = find_command(&commands, &text("  /review src/a.rs now")).unwrap();
        assert_eq!(cmd.name, "review");
        assert_eq!(args, "src/a.rs now");
        assert_eq!(rest, Vec::<UserContent>::new());
        assert_eq!(find_command(&commands, &text("/fix")).unwrap().1, "");
        assert!(find_command(&commands, &text("/other x")).is_none());
        assert!(find_command(&commands, &text("review")).is_none());
        assert!(find_command(&commands, &UserInput { content: vec![] }).is_none());
    }
}
