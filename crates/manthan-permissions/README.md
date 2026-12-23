# manthan-permissions

The permission engine (ARCHITECTURE-PLAN §11): modes (`plan`, `default`, `accept-edits`,
`bypass`), allow/ask/deny rules from the user, project and local `settings.json` files, session
approvals, default sensitive-path denies, and shell-command parsing (tree-sitter-bash) so each
sub-command of `a && b | c` is checked on its own. Also the `ApprovalUi` trait the CLI
implements.

Fakes (`StaticPermissionEngine`, `ScriptedApprovalUi`) are in `testing`, behind `test-util`.

Owner: workstream 2.C. Contract: `docs/specs/agent-interfaces.md` § Permissions.
