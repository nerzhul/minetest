// Generic typed command transport (F02) + feature-owned handlers (F10 step 7).
//
// F02 supplies only the transport: the C++ side parses the stock `/factuanti_*`
// chat command into a `CommandEnvelope`, enforces the feature-declared privilege
// through `Server::checkPriv()` (queried via `command_required_priv`), and emits
// the stock response packets (chat message / `TOCLIENT_SHOW_FORMSPEC`). Feature
// owners register handlers here that own the parsing details, diagnostics and
// view models. This is internal typed data — never a new client packet — and
// holds no C++ game rules. F10 owns `factuanti_tech`; F17/F23/F24/F25 register
// their own handlers later without an F17 dispatcher prerequisite.

use crate::sim::FactorySim;
use crate::ui::formspec::build_tech_tree_formspec;

/// A typed command envelope (F02 transport): the command name (without the
/// leading slash), the requesting peer and the raw bounded arguments. Built by
/// the C++ transport from the stock `/factuanti_*` chat command. The required
/// privilege is queried separately (`command_required_priv`) so the transport
/// can `checkPriv()` before dispatching; the handler id is implicit in the
/// command name via the registry below.
#[derive(Debug)]
pub struct CommandEnvelope<'a> {
    /// Command name without the leading slash, e.g. "factuanti_tech".
    pub command: &'a str,
    /// Requesting peer id (diagnostics/ownership). Read-only views ignore it;
    /// staged until a handler needs it (a future priv-gated or per-player
    /// command will read it).
    #[allow(dead_code)] // F02: staged for handler ownership/diagnostics.
    pub peer_id: u32,
    /// Raw arguments after the command name (handler-owned parsing).
    pub args: &'a str,
}

/// A handler response: an optional chat line and/or a read-only formspec to
/// show. The C++ transport emits these through stock packets. Feature views are
/// read-only — no mutating fields — unless the owning feature defines a mutation
/// through the canonical batch path (F02/F04/F08).
#[derive(Debug, Default)]
pub struct CommandResponse {
    /// Optional chat line returned to the requester.
    pub chat: Option<String>,
    /// Optional read-only formspec to show.
    pub formspec: Option<String>,
    /// The formspec form name (only meaningful with `formspec`).
    pub formname: String,
}

type CommandHandler = fn(&FactorySim, &str) -> CommandResponse;

/// One registered feature command: its name, the privilege it requires (None =
/// every player) and its handler. Adding a feature command is adding an entry
/// here — the transport itself is never edited per feature.
struct CommandSpec {
    name: &'static str,
    required_priv: Option<&'static str>,
    handler: CommandHandler,
}

/// The feature handler registry (F02 transport, feature-owned handlers).
const COMMAND_HANDLERS: &[CommandSpec] = &[CommandSpec {
    name: "factuanti_tech",
    // Read-only progression view, available to every player (F10 step 7).
    required_priv: None,
    handler: tech_handler,
}];

/// The privilege a command requires, or None for every-player / unknown
/// commands. The C++ transport queries it through `factory_command_required_priv`
/// and calls `Server::checkPriv()` with it before dispatching (F02 step 4); a
/// None means no privilege gate.
pub fn command_required_priv(command: &str) -> Option<&'static str> {
    COMMAND_HANDLERS
        .iter()
        .find(|spec| spec.name == command)
        .and_then(|spec| spec.required_priv)
}

/// Dispatch a command envelope to its registered feature handler. Unknown
/// commands return a typed error response and never mutate anything.
pub fn dispatch_command(envelope: &CommandEnvelope, sim: &FactorySim) -> CommandResponse {
    if let Some(spec) = COMMAND_HANDLERS
        .iter()
        .find(|spec| spec.name == envelope.command)
    {
        return (spec.handler)(sim, envelope.args);
    }
    CommandResponse {
        chat: Some(format!("Unknown Factuanti command: {}", envelope.command)),
        ..Default::default()
    }
}

/// F10 `/factuanti_tech` handler (step 7): the read-only progression tech tree.
/// Available to every player; contains no admin mutation. The view is global
/// state, so the arguments are ignored.
fn tech_handler(sim: &FactorySim, _args: &str) -> CommandResponse {
    CommandResponse {
        chat: None,
        formspec: Some(build_tech_tree_formspec(sim)),
        formname: "factuanti tech".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope<'a>(command: &'a str, args: &'a str) -> CommandEnvelope<'a> {
        CommandEnvelope {
            command,
            peer_id: 7,
            args,
        }
    }

    #[test]
    fn tech_command_returns_read_only_tech_tree() {
        let sim = FactorySim::new(2);
        let response = dispatch_command(&envelope("factuanti_tech", ""), &sim);
        // The read-only view: a formspec, no chat, a stable form name.
        assert!(
            response.formspec.is_some(),
            "tech command must show a formspec"
        );
        assert!(response.chat.is_none(), "tech command shows no chat line");
        assert_eq!(response.formname, "factuanti tech");
        let fs = response.formspec.unwrap();
        assert!(fs.contains("Progression"), "tech tree header: {}", fs);
        assert!(fs.contains("Coal Discovery"), "milestone listed: {}", fs);
        assert!(fs.contains("Moon Shot"), "endgame milestone listed: {}", fs);
        // Read-only: no mutating controls a client could submit.
        for forbidden in ["button[", "list[", "textlist[", "field[", "dropdown["] {
            assert!(
                !fs.contains(forbidden),
                "read-only view must not contain {forbidden}: {}",
                fs
            );
        }
    }

    #[test]
    fn dispatch_does_not_mutate_the_sim() {
        let mut sim = FactorySim::new(2);
        // Complete M0 so the ceiling is non-zero, then dispatch must not change
        // any progression state (the view is read-only).
        sim.note_ore_mined(2);
        let mut buffer = vec![crate::sim::delta::SimDelta::dummy(); 64];
        sim.tick_blocking();
        let _ = sim.poll_deltas(&mut buffer);
        let ceiling_before = sim.tech_ceiling();
        assert_eq!(ceiling_before, 1, "precondition: M0 completed");

        let _ = dispatch_command(&envelope("factuanti_tech", ""), &sim);
        assert_eq!(
            sim.tech_ceiling(),
            ceiling_before,
            "dispatching a read-only command must not change the ceiling"
        );
    }

    #[test]
    fn unknown_command_returns_typed_error() {
        let sim = FactorySim::new(2);
        let response = dispatch_command(&envelope("factuanti_nope", "x"), &sim);
        assert!(
            response.formspec.is_none(),
            "unknown command shows no formspec"
        );
        let chat = response.chat.expect("unknown command returns a chat error");
        assert!(
            chat.contains("Unknown Factuanti command"),
            "error chat: {}",
            chat
        );
        assert!(
            chat.contains("factuanti_nope"),
            "names the command: {}",
            chat
        );
    }

    #[test]
    fn tech_command_requires_no_privilege() {
        // F10 step 7: /factuanti_tech is available to every player.
        assert_eq!(command_required_priv("factuanti_tech"), None);
        // An unregistered command has no declared privilege either.
        assert_eq!(command_required_priv("factuanti_unknown"), None);
        // F02 step 4: the priv query is the ownership matrix the C++ transport
        // enforces before dispatch. The registry declares exactly the feature
        // commands (the transport is never edited per feature): factuanti_tech
        // is the read-only F10 progression view — every player, no gate. A
        // priv-gated command (F17/F23/F24/F25, later waves) declares its
        // privilege here and the transport rejects a lacking peer before any
        // mutation.
        assert_eq!(COMMAND_HANDLERS.len(), 1, "one feature command registered");
        assert_eq!(COMMAND_HANDLERS[0].name, "factuanti_tech");
        assert_eq!(COMMAND_HANDLERS[0].required_priv, None);
    }
}
