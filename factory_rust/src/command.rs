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

use crate::content::item_registry;
use crate::sim::{FactorySim, PlayerActionResult, PlayerInventoryAction};
use crate::ui::formspec::build_tech_tree_formspec;

/// A typed command envelope (F02 transport): the command name (without the
/// leading slash), the requesting peer and the raw bounded arguments. Built by
/// the C++ transport from the stock chat command. The required privilege is
/// queried separately (`command_required_priv`) so the transport can
/// `checkPriv()` before dispatching; the handler id is implicit in the command
/// name via the registry below.
#[derive(Debug)]
pub struct CommandEnvelope<'a> {
    /// Command name without the leading slash, e.g. "factuanti_tech".
    pub command: &'a str,
    /// Requesting peer id (diagnostics/ownership); carried into the
    /// `CommandContext` for a mutating handler. Staged — the read-only and
    /// the first mutating handler (giveme) key off the player name, so no
    /// handler reads it yet (a future priv/ownership-gated command will).
    #[allow(dead_code)]
    pub peer_id: u32,
    /// Raw arguments after the command name (handler-owned parsing).
    pub args: &'a str,
}

/// The requesting player's context for a MUTATING handler: the canonical
/// player key (the same keying as the guidance/ownership/player-inventory FFI
/// — the player name, resolved C++-side so Rust stays free of a peer registry),
/// the requesting peer id (diagnostics/ownership), and the raw arguments
/// (owned, so the handler fn pointer stays lifetime-free). The handler parses
/// `args` itself (handler-owned parsing, F02).
#[derive(Debug)]
pub struct CommandContext {
    pub player_key: String,
    /// Staged (diagnostics/ownership) — see `CommandEnvelope::peer_id`.
    #[allow(dead_code)]
    pub peer_id: u32,
    pub args: String,
    /// Increment 3b-iv `/pulverize`: the requester's WIELDED (selected
    /// hotbar) slot index — `Player::getWieldIndex()`, engine-side state the
    /// store does not track (the selected slot lives on the player object,
    /// not in the inventory lists). The C++ transport fills it from the
    /// requester; only the wielded-slot command reads it.
    #[allow(dead_code)]
    pub wield_index: u32,
}

/// A handler response: a chat line, an optional read-only formspec, and (for
/// a mutating handler) the mutation report. `inventory_mutated` +
/// `affected_player` tell the C++ transport to rebuild that player's mirror
/// and re-send the inventory.
#[derive(Debug, Default)]
pub struct CommandResponse {
    pub chat: Option<String>,
    pub formspec: Option<String>,
    /// Only meaningful alongside `formspec`.
    pub formname: String,
    /// The player store changed (for `affected_player`).
    pub inventory_mutated: bool,
    pub affected_player: Option<String>,
    /// Set when a handler parsed a target whose store is not bootstrapped
    /// yet: the C++ transport resolves that player (online check), bootstraps
    /// their store from native and re-dispatches, so the handler applies on
    /// the second pass. Two-phase because the target store can only be
    /// bootstrapped C++-side and the target name is handler-parsed (Rust
    /// holds no player registry).
    pub awaiting_target_bootstrap: bool,
    /// A chat line for `affected_player` (the `/give` receiver), distinct from
    /// `chat` (returned to the requester). None when the requester is the
    /// target or no separate notification is needed.
    pub affected_player_chat: Option<String>,
}

/// A read-only handler: a view over the sim (no mutation, no transaction).
type CommandHandler = fn(&FactorySim, &str) -> CommandResponse;
/// A mutating handler: runs under the active SimWriteTransaction (the FFI
/// guard) and may change the player's store.
type CommandHandlerMut = fn(&mut FactorySim, &CommandContext) -> CommandResponse;

/// One registered feature command: its name, the privilege it requires (None =
/// every player) and its handler (read-only view or mutating store change).
/// Adding a feature command is adding an entry here — the transport itself is
/// never edited per feature.
enum HandlerSpec {
    ReadOnly(CommandHandler),
    Mutating(CommandHandlerMut),
}

struct CommandSpec {
    name: &'static str,
    required_priv: Option<&'static str>,
    handler: HandlerSpec,
}

/// The feature command registry. The C++ dispatcher matches a parsed chat
/// command against it; an unregistered command falls through to the builtin
/// Lua chat hook.
const COMMAND_HANDLERS: &[CommandSpec] = &[
    CommandSpec {
        name: "factuanti_tech",
        required_priv: None,
        handler: HandlerSpec::ReadOnly(tech_handler),
    },
    CommandSpec {
        // Bootstrap an admin with "give" (or "privs") in <world>/auth.txt.
        name: "giveme",
        required_priv: Some("give"),
        handler: HandlerSpec::Mutating(giveme_handler),
    },
    CommandSpec {
        name: "give",
        required_priv: Some("give"),
        handler: HandlerSpec::Mutating(give_handler),
    },
    CommandSpec {
        // Self-only: the stock "clear another player" variant needs a server
        // priv the single-priv registry does not model.
        name: "clearinv",
        required_priv: Some("give"),
        handler: HandlerSpec::Mutating(clearinv_handler),
    },
    CommandSpec {
        name: "pulverize",
        required_priv: Some("give"),
        handler: HandlerSpec::Mutating(pulverize_handler),
    },
];

/// The privilege a command requires, or None for every-player / unknown
/// commands. The C++ transport calls `Server::checkPriv()` with it before
/// dispatching; None means no privilege gate.
pub fn command_required_priv(command: &str) -> Option<&'static str> {
    COMMAND_HANDLERS
        .iter()
        .find(|spec| spec.name == command)
        .and_then(|spec| spec.required_priv)
}

/// True when `command` is a registered command. The C++ dispatcher matches a
/// parsed chat command against the registry; an unregistered command falls
/// through to the builtin Lua chat hook (the registry never swallows a command
/// it does not own).
pub fn command_is_registered(command: &str) -> bool {
    COMMAND_HANDLERS.iter().any(|spec| spec.name == command)
}

/// True when `command`'s handler mutates the sim. The C++ transport dispatches
/// a mutating command under a SimWriteTransaction and rebuilds the affected
/// player's mirror + re-sends the inventory afterwards (the response reports
/// it); a read-only command uses the plain `dispatch_command` path.
pub fn command_mutates(command: &str) -> bool {
    COMMAND_HANDLERS
        .iter()
        .any(|spec| spec.name == command && matches!(spec.handler, HandlerSpec::Mutating(_)))
}

/// Dispatch a READ-ONLY command envelope to its registered feature handler.
/// Unknown commands return a typed error response and never mutate anything.
/// A mutating command dispatched here is refused (the transport must use
/// `dispatch_command_mut` under a transaction).
pub fn dispatch_command(envelope: &CommandEnvelope, sim: &FactorySim) -> CommandResponse {
    if let Some(spec) = COMMAND_HANDLERS
        .iter()
        .find(|spec| spec.name == envelope.command)
    {
        if let HandlerSpec::ReadOnly(handler) = spec.handler {
            return (handler)(sim, envelope.args);
        }
        return CommandResponse {
            chat: Some(format!(
                "command '{}' is mutating — use the mutating dispatch",
                envelope.command
            )),
            ..Default::default()
        };
    }
    CommandResponse {
        chat: Some(format!("Unknown Factuanti command: {}", envelope.command)),
        ..Default::default()
    }
}

/// Dispatch a MUTATING command envelope under the active SimWriteTransaction
/// (the FFI `factory_dispatch_command_mut_locked` guards it). Only registered
/// mutating handlers run; a read-only or unknown command returns a typed error
/// (never a partial mutation).
pub fn dispatch_command_mut(
    envelope: &CommandEnvelope,
    ctx: &CommandContext,
    sim: &mut FactorySim,
) -> CommandResponse {
    if let Some(spec) = COMMAND_HANDLERS
        .iter()
        .find(|spec| spec.name == envelope.command)
    {
        if let HandlerSpec::Mutating(handler) = spec.handler {
            return (handler)(sim, ctx);
        }
        return CommandResponse {
            chat: Some(format!("command '{}' is not mutating", envelope.command)),
            ..Default::default()
        };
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
        ..Default::default()
    }
}

/// `/giveme <item> [count]` — the admin/dev bootstrap give (Increment 3a).
/// Mutating: the stack goes into the player's authoritative main list through
/// the shared PUT rule (merge-then-fill), so the store stays the single source
/// of truth and the C++ transport rebuilds the mirror + re-sends afterwards.
/// The store must already exist (the C++ dispatcher bootstraps it before
/// dispatching); an absent store refuses cleanly (no mutation reported).
fn giveme_handler(sim: &mut FactorySim, ctx: &CommandContext) -> CommandResponse {
    let mut resp = CommandResponse::default();
    let mut tokens = ctx.args.split_whitespace();
    let item = match tokens.next() {
        Some(tok) => tok.to_string(),
        None => {
            resp.chat = Some("Usage: /giveme <item> [count]".to_string());
            return resp;
        }
    };
    let mut count: u32 = 1;
    if let Some(ctok) = tokens.next() {
        match ctok.parse::<u32>() {
            Ok(v) if v >= 1 => count = v.min(0xFFFF),
            _ => {
                resp.chat = Some(format!(
                    "Usage: /giveme <item> [count] — bad count '{}'",
                    ctok
                ));
                return resp;
            }
        }
    }
    // The item must resolve in the unified registry (the store is keyed by
    // registry id — never a second C++ name table).
    let id = item_registry().name_to_id(&item);
    if id == 0 {
        resp.chat = Some(format!("unknown item '{}'", item));
        return resp;
    }
    let action = PlayerInventoryAction {
        action: PlayerInventoryAction::PUT,
        from_list: String::new(),
        from_slot: -1,
        to_list: "main".to_string(),
        to_slot: -1,
        item_id: id as u32,
        count,
        wear: 0,
    };
    let result = sim.apply_player_action(&ctx.player_key, &action);
    if result.status == PlayerActionResult::APPLIED {
        resp.inventory_mutated = true;
        resp.affected_player = Some(ctx.player_key.clone());
        if result.leftover == 0 {
            resp.chat = Some(format!("Gave {}x {} to {}.", count, item, ctx.player_key));
        } else {
            resp.chat = Some(format!(
                "Gave {}x {} (inventory full — {} did not fit).",
                count - result.leftover,
                item,
                result.leftover
            ));
        }
    } else {
        // No store (the dispatcher's bootstrap failed) or a refused PUT:
        // nothing mutated, reported cleanly.
        resp.chat = Some(format!(
            "could not give {}: player inventory unavailable.",
            item
        ));
    }
    resp
}

/// `/give <name> <item> [count] [wear]`: the stack goes into the TARGET
/// player's main list (the shared PUT merge-then-fill rule). Two-phase for a
/// target whose store is not bootstrapped yet — see `awaiting_target_bootstrap`.
fn give_handler(sim: &mut FactorySim, ctx: &CommandContext) -> CommandResponse {
    let mut resp = CommandResponse::default();
    let mut tokens = ctx.args.split_whitespace();
    let target = match tokens.next() {
        Some(tok) => tok.to_string(),
        None => {
            resp.chat = Some("Name and ItemString required.".to_string());
            return resp;
        }
    };
    let item = match tokens.next() {
        Some(tok) => tok.to_string(),
        None => {
            resp.chat = Some("Name and ItemString required.".to_string());
            return resp;
        }
    };
    let mut count: u32 = 1;
    if let Some(ctok) = tokens.next() {
        match ctok.parse::<u32>() {
            Ok(v) if v >= 1 => count = v.min(0xFFFF),
            _ => {
                resp.chat = Some(format!(
                    "Usage: /give <name> <item> [count] [wear] — bad count '{}'",
                    ctok
                ));
                return resp;
            }
        }
    }
    let mut wear: u32 = 0;
    if let Some(wtok) = tokens.next() {
        match wtok.parse::<u32>() {
            Ok(v) => wear = v.min(0xFFFF),
            _ => {
                resp.chat = Some(format!(
                    "Usage: /give <name> <item> [count] [wear] — bad wear '{}'",
                    wtok
                ));
                return resp;
            }
        }
    }
    // The item must resolve in the unified registry (the store is keyed by
    // registry id — never a second C++ name table).
    let id = item_registry().name_to_id(&item);
    if id == 0 {
        resp.chat = Some("Cannot give an unknown item.".to_string());
        return resp;
    }

    // Phase discriminator: the target's store must exist (be bootstrapped
    // from native) before the PUT. Absent -> ask the C++ transport to
    // resolve + bootstrap + re-dispatch (no mutation this pass).
    if !sim.player_inventory_at(&target) {
        resp.awaiting_target_bootstrap = true;
        resp.affected_player = Some(target);
        return resp;
    }

    // Phase 2 — the target's store is present: apply the PUT.
    let action = PlayerInventoryAction {
        action: PlayerInventoryAction::PUT,
        from_list: String::new(),
        from_slot: -1,
        to_list: "main".to_string(),
        to_slot: -1,
        item_id: id as u32,
        count,
        wear,
    };
    let result = sim.apply_player_action(&target, &action);
    if result.status != PlayerActionResult::APPLIED {
        // A refused PUT (the target's list shape diverged): nothing mutated.
        resp.chat = Some(format!(
            "{} could not be added to {}'s inventory.",
            item, target
        ));
        return resp;
    }

    resp.inventory_mutated = true;
    resp.affected_player = Some(target.clone());
    let stackstr = format!("{}x {}", count, item);
    let self_give = target == ctx.player_key;
    // Partiality (the stock /give contract): full / partial / none.
    let (giver_line, receiver_line) = if result.leftover == 0 {
        (
            if self_give {
                format!("{} added to your inventory.", stackstr)
            } else {
                format!("{} added to {}'s inventory.", stackstr, target)
            },
            format!("{} added to your inventory.", stackstr),
        )
    } else if result.leftover >= count {
        (
            if self_give {
                format!("{} could not be added to your inventory.", stackstr)
            } else {
                format!("{} could not be added to {}'s inventory.", stackstr, target)
            },
            format!("{} could not be added to your inventory.", stackstr),
        )
    } else {
        let placed = count - result.leftover;
        let placed_str = format!("{}x {}", placed, item);
        (
            if self_give {
                format!("{} partially added to your inventory.", placed_str)
            } else {
                format!("{} partially added to {}'s inventory.", placed_str, target)
            },
            format!("{} partially added to your inventory.", placed_str),
        )
    };
    resp.chat = Some(giver_line);
    if !self_give {
        resp.affected_player_chat = Some(receiver_line);
    }
    resp
}

/// `/clearinv`: clears the requester's own main/craft/craftpreview lists.
/// Self-only — the stock "clear another player" variant needs a server priv
/// the single-priv registry does not model.
fn clearinv_handler(sim: &mut FactorySim, ctx: &CommandContext) -> CommandResponse {
    let mut resp = CommandResponse::default();
    if !sim.player_inventory_at(&ctx.player_key) {
        resp.chat = Some("Inventory unavailable.".to_string());
        return resp;
    }
    let mut cleared_total = 0u32;
    for list in ["main", "craft", "craftpreview"] {
        let action = PlayerInventoryAction {
            action: PlayerInventoryAction::CLEAR,
            from_list: list.to_string(),
            from_slot: -1,
            to_list: String::new(),
            to_slot: -1,
            item_id: 0,
            count: 0,
            wear: 0,
        };
        let result = sim.apply_player_action(&ctx.player_key, &action);
        if result.status == PlayerActionResult::APPLIED {
            cleared_total += result.moved;
        }
    }
    resp.inventory_mutated = cleared_total > 0;
    resp.affected_player = Some(ctx.player_key.clone());
    resp.chat = Some(if cleared_total > 0 {
        format!("Cleared your inventory ({} items removed).", cleared_total)
    } else {
        "Your inventory was already empty.".to_string()
    });
    resp
}

/// `/pulverize`: destroys the requester's held item (the wielded slot
/// `main[wield_index]`). The wield index is engine-side state (the selected
/// hotbar slot) the store does not track — the C++ transport passes it.
fn pulverize_handler(sim: &mut FactorySim, ctx: &CommandContext) -> CommandResponse {
    let mut resp = CommandResponse::default();
    if !sim.player_inventory_at(&ctx.player_key) {
        resp.chat = Some("Unable to pulverize, no player.".to_string());
        return resp;
    }
    let wield = ctx.wield_index as usize;
    let held = sim
        .get_player_inventory(&ctx.player_key)
        .and_then(|inv| inv.get_list("main"))
        .and_then(|list| list.get(wield));
    let held_stack = match held {
        Some(stack) if !stack.is_empty() => stack,
        _ => {
            resp.chat = Some("Unable to pulverize, no item in hand.".to_string());
            return resp;
        }
    };
    // Destroy the held stack: TAKE the whole slot (empties it).
    let action = PlayerInventoryAction {
        action: PlayerInventoryAction::TAKE,
        from_list: "main".to_string(),
        from_slot: wield as i32,
        to_list: String::new(),
        to_slot: -1,
        item_id: 0,
        count: held_stack.count as u32,
        wear: 0,
    };
    let result = sim.apply_player_action(&ctx.player_key, &action);
    if result.status != PlayerActionResult::APPLIED {
        resp.chat = Some("Unable to pulverize.".to_string());
        return resp;
    }
    let name = item_registry().id_to_name(held_stack.item_id);
    resp.inventory_mutated = true;
    resp.affected_player = Some(ctx.player_key.clone());
    resp.chat = Some(format!(
        "An item was pulverized: {}x {}.",
        held_stack.count, name
    ));
    resp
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
        // Increment 3a: /giveme is the admin bootstrap give, gated on the
        // standard "give" privilege (the same gate the engine builtin uses).
        assert_eq!(command_required_priv("giveme"), Some("give"));
        // Increment 3b-i: /give (the stock command migrated to the registry)
        // carries the SAME "give" gate.
        assert_eq!(command_required_priv("give"), Some("give"));
        // Increment 3b-iv: /clearinv + /pulverize (stock admin commands
        // migrated to the registry) carry the SAME "give" gate.
        assert_eq!(command_required_priv("clearinv"), Some("give"));
        assert_eq!(command_required_priv("pulverize"), Some("give"));
        // F02 step 4: the priv query is the ownership matrix the C++ transport
        // enforces before dispatch. The registry declares the feature commands
        // (the transport is never edited per feature): factuanti_tech (read-only
        // F10 view, every player), giveme, give, clearinv and pulverize
        // (mutating, "give"-gated — the same gate the engine builtin uses). A
        // priv-gated command rejects a lacking peer before any mutation.
        assert_eq!(
            COMMAND_HANDLERS.len(),
            5,
            "five feature commands registered"
        );
        assert_eq!(COMMAND_HANDLERS[0].name, "factuanti_tech");
        assert_eq!(COMMAND_HANDLERS[0].required_priv, None);
        assert_eq!(COMMAND_HANDLERS[1].name, "giveme");
        assert_eq!(COMMAND_HANDLERS[1].required_priv, Some("give"));
        assert_eq!(COMMAND_HANDLERS[2].name, "give");
        assert_eq!(COMMAND_HANDLERS[2].required_priv, Some("give"));
        assert_eq!(COMMAND_HANDLERS[3].name, "clearinv");
        assert_eq!(COMMAND_HANDLERS[3].required_priv, Some("give"));
        assert_eq!(COMMAND_HANDLERS[4].name, "pulverize");
        assert_eq!(COMMAND_HANDLERS[4].required_priv, Some("give"));
    }

    #[test]
    fn registry_membership_and_mutability_queries() {
        // The C++ dispatcher matches a parsed chat command against the
        // registry: registered commands dispatch (read-only or mutating),
        // unregistered fall through to the builtin Lua hook.
        assert!(command_is_registered("factuanti_tech"));
        assert!(command_is_registered("giveme"));
        assert!(command_is_registered("give"));
        assert!(command_is_registered("clearinv"));
        assert!(command_is_registered("pulverize"));
        assert!(!command_is_registered("factuanti_unknown"));
        assert!(!command_is_registered(""));
        // factuanti_tech is read-only; giveme, give, clearinv, pulverize mutate.
        assert!(!command_mutates("factuanti_tech"));
        assert!(command_mutates("giveme"));
        assert!(command_mutates("give"));
        assert!(command_mutates("clearinv"));
        assert!(command_mutates("pulverize"));
        assert!(!command_mutates("factuanti_unknown"));
    }

    fn context(key: &str, args: &str) -> CommandContext {
        CommandContext {
            player_key: key.to_string(),
            peer_id: 7,
            args: args.to_string(),
            wield_index: 0,
        }
    }

    /// A context with a specific wield index (the `/pulverize` tests).
    fn context_wield(key: &str, args: &str, wield_index: u32) -> CommandContext {
        CommandContext {
            wield_index,
            ..context(key, args)
        }
    }

    #[test]
    fn clearinv_handler_empties_the_requesters_lists() {
        // Increment 3b-iv: /clearinv (self-only) empties main/craft/craftpreview.
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4), ("craft", 9), ("craftpreview", 1)]));
        let coal = item_registry().name_to_id("factuanti:coal");
        assert_ne!(coal, 0);
        // Seed main[0] + craft[0] with coal x7 each (inline PUT).
        for (list, slot) in [("main", 0), ("craft", 0)] {
            let put = PlayerInventoryAction {
                action: PlayerInventoryAction::PUT,
                from_list: String::new(),
                from_slot: -1,
                to_list: list.to_string(),
                to_slot: slot,
                item_id: coal as u32,
                count: 7,
                wear: 0,
            };
            assert_eq!(
                sim.apply_player_action(key, &put).status,
                PlayerActionResult::APPLIED
            );
        }
        let g = sim.current_generation();
        let response = dispatch_command_mut(&envelope("clearinv", ""), &context(key, ""), &mut sim);
        assert!(response.inventory_mutated, "the clear reports the mutation");
        assert_eq!(response.affected_player.as_deref(), Some(key));
        assert!(sim.current_generation() > g, "a real clear bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert!(inv.get_list("main").unwrap().is_empty(), "main emptied");
        assert!(inv.get_list("craft").unwrap().is_empty(), "craft emptied");
        // Already empty: a no-op success, no mutation reported, no bump.
        let g2 = sim.current_generation();
        let response = dispatch_command_mut(&envelope("clearinv", ""), &context(key, ""), &mut sim);
        assert!(!response.inventory_mutated, "already empty: no mutation");
        assert_eq!(sim.current_generation(), g2);
    }

    #[test]
    fn pulverize_handler_destroys_the_held_item() {
        // Increment 3b-iv: /pulverize destroys the wielded slot main[wield_index].
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        let coal = item_registry().name_to_id("factuanti:coal");
        assert_ne!(coal, 0);
        // Seed main[2] with coal x9 (the wielded slot, wield_index 2).
        let put = PlayerInventoryAction {
            action: PlayerInventoryAction::PUT,
            from_list: String::new(),
            from_slot: -1,
            to_list: "main".to_string(),
            to_slot: 2,
            item_id: coal as u32,
            count: 9,
            wear: 0,
        };
        assert_eq!(
            sim.apply_player_action(key, &put).status,
            PlayerActionResult::APPLIED
        );
        let g = sim.current_generation();
        let response = dispatch_command_mut(
            &envelope("pulverize", ""),
            &context_wield(key, "", 2),
            &mut sim,
        );
        assert!(response.inventory_mutated, "the pulverize reports it");
        assert_eq!(response.affected_player.as_deref(), Some(key));
        assert!(sim.current_generation() > g, "a real pulverize bumps");
        let inv = sim.get_player_inventory(key).unwrap();
        assert!(
            inv.get_list("main").unwrap().get(2).unwrap().is_empty(),
            "the wielded slot is emptied"
        );
        // An empty hand: a clean refusal, no mutation, no bump.
        let g2 = sim.current_generation();
        let response = dispatch_command_mut(
            &envelope("pulverize", ""),
            &context_wield(key, "", 2),
            &mut sim,
        );
        assert!(!response.inventory_mutated, "empty hand: no mutation");
        assert_eq!(sim.current_generation(), g2);
        assert!(
            response
                .chat
                .as_deref()
                .unwrap()
                .contains("no item in hand"),
            "chat: {:?}",
            response.chat
        );
    }

    #[test]
    fn giveme_handler_adds_to_the_player_store() {
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        let coal = item_registry().name_to_id("factuanti:coal");
        assert_ne!(coal, 0);
        let g = sim.current_generation();

        let response = dispatch_command_mut(
            &envelope("giveme", "factuanti:coal 3"),
            &context(key, "factuanti:coal 3"),
            &mut sim,
        );
        assert!(response.inventory_mutated, "a give reports the mutation");
        assert_eq!(response.affected_player.as_deref(), Some(key));
        let chat = response.chat.expect("a give reports a chat line");
        assert!(chat.contains("Gave 3x"), "chat: {}", chat);
        assert!(sim.current_generation() > g, "the store mutation bumps");
        // The coal landed in main (merge-then-fill).
        let inv = sim.get_player_inventory(key).unwrap();
        let main = inv.get_list("main").unwrap();
        let total: u32 = main
            .slots
            .iter()
            .filter(|s| s.item_id == coal)
            .map(|s| s.count as u32)
            .sum();
        assert_eq!(total, 3, "3 coal in main");
    }

    #[test]
    fn give_handler_phase1_requests_target_bootstrap_when_store_absent() {
        // The target's store is absent: the handler reports the target for
        // the C++ transport to resolve + bootstrap + re-dispatch, and mutates
        // NOTHING this pass.
        let mut sim = FactorySim::new(2);
        let giver = "alice";
        assert!(sim.create_player_inventory(giver, &[("main", 4)]));
        let g = sim.current_generation();

        let response = dispatch_command_mut(
            &envelope("give", "bob factuanti:coal 3"),
            &context(giver, "bob factuanti:coal 3"),
            &mut sim,
        );
        assert!(
            response.awaiting_target_bootstrap,
            "phase 1 asks for bootstrap"
        );
        assert_eq!(response.affected_player.as_deref(), Some("bob"));
        assert!(!response.inventory_mutated, "phase 1 mutates nothing");
        assert!(response.chat.is_none(), "phase 1 has no requester line yet");
        assert_eq!(
            sim.current_generation(),
            g,
            "no mutation, no generation bump"
        );
        // bob's store was NOT created by the handler.
        assert!(!sim.player_inventory_at("bob"));
    }

    #[test]
    fn give_handler_phase2_applies_to_the_target_store() {
        // The target's store exists (bootstrapped by the C++ transport after
        // phase 1): the handler applies the PUT to the TARGET (not the giver).
        let mut sim = FactorySim::new(2);
        let giver = "alice";
        let target = "bob";
        assert!(sim.create_player_inventory(giver, &[("main", 4)]));
        assert!(sim.create_player_inventory(target, &[("main", 4)]));
        let coal = item_registry().name_to_id("factuanti:coal");
        assert_ne!(coal, 0);
        let g = sim.current_generation();

        let response = dispatch_command_mut(
            &envelope("give", "bob factuanti:coal 3"),
            &context(giver, "bob factuanti:coal 3"),
            &mut sim,
        );
        assert!(response.inventory_mutated, "phase 2 reports the mutation");
        assert_eq!(response.affected_player.as_deref(), Some(target));
        assert!(!response.awaiting_target_bootstrap);
        // The receiver notification is separate from the requester line.
        assert!(response.chat.is_some(), "the giver gets a line");
        assert!(
            response.affected_player_chat.is_some(),
            "bob gets a receiver notification"
        );
        assert!(sim.current_generation() > g, "the store mutation bumps");
        // The coal landed in BOB's main (the target), not alice's.
        let bob_total: u32 = sim
            .get_player_inventory(target)
            .unwrap()
            .get_list("main")
            .unwrap()
            .slots
            .iter()
            .filter(|s| s.item_id == coal)
            .map(|s| s.count as u32)
            .sum();
        assert_eq!(bob_total, 3, "3 coal in bob's main");
        let alice_total: u32 = sim
            .get_player_inventory(giver)
            .unwrap()
            .get_list("main")
            .unwrap()
            .slots
            .iter()
            .filter(|s| s.item_id == coal)
            .map(|s| s.count as u32)
            .sum();
        assert_eq!(alice_total, 0, "alice's main untouched");
    }

    #[test]
    fn give_handler_self_give_has_no_separate_receiver_line() {
        // /give <self> — the requester IS the target: one line ("your
        // inventory"), no separate receiver notification.
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        let response = dispatch_command_mut(
            &envelope("give", "alice factuanti:coal 2"),
            &context(key, "alice factuanti:coal 2"),
            &mut sim,
        );
        assert!(response.inventory_mutated);
        assert_eq!(response.affected_player.as_deref(), Some(key));
        assert!(
            response.affected_player_chat.is_none(),
            "self-give: no receiver line"
        );
        let chat = response.chat.expect("a chat line");
        assert!(chat.contains("your inventory"), "chat: {}", chat);
    }

    #[test]
    fn give_handler_rejects_unknown_item_and_missing_args() {
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        // Unknown item: a clean error, no bootstrap request, no mutation.
        let response = dispatch_command_mut(
            &envelope("give", "alice factuanti:not_a_real_item 1"),
            &context(key, "alice factuanti:not_a_real_item 1"),
            &mut sim,
        );
        assert!(!response.awaiting_target_bootstrap);
        assert!(!response.inventory_mutated);
        assert!(response.chat.as_deref().unwrap().contains("unknown item"));
        // Missing args: the stock "Name and ItemString required." contract.
        let response = dispatch_command_mut(&envelope("give", ""), &context(key, ""), &mut sim);
        assert!(response.chat.as_deref().unwrap().contains("required"));
        let response =
            dispatch_command_mut(&envelope("give", "alice"), &context(key, "alice"), &mut sim);
        assert!(response.chat.as_deref().unwrap().contains("required"));
    }

    #[test]
    fn giveme_unknown_item_refuses_without_mutating() {
        let mut sim = FactorySim::new(2);
        let key = "alice";
        assert!(sim.create_player_inventory(key, &[("main", 4)]));
        let g = sim.current_generation();
        let response = dispatch_command_mut(
            &envelope("giveme", "factuanti:not_a_thing"),
            &context(key, "factuanti:not_a_thing"),
            &mut sim,
        );
        assert!(
            !response.inventory_mutated,
            "a refused give mutates nothing"
        );
        assert!(response.affected_player.is_none());
        let chat = response.chat.expect("a refused give reports why");
        assert!(chat.contains("unknown item"), "chat: {}", chat);
        assert_eq!(sim.current_generation(), g, "no mutation, no bump");
    }

    #[test]
    fn giveme_reports_capacity_leftover() {
        let mut sim = FactorySim::new(2);
        let key = "alice";
        // A 1-slot main: coal (stack_max 999) x2000 → 999 fit, 1001 leftover.
        assert!(sim.create_player_inventory(key, &[("main", 1)]));
        let response = dispatch_command_mut(
            &envelope("giveme", "factuanti:coal 2000"),
            &context(key, "factuanti:coal 2000"),
            &mut sim,
        );
        assert!(response.inventory_mutated);
        let chat = response.chat.expect("a partial give reports the leftover");
        assert!(chat.contains("1001 did not fit"), "chat: {}", chat);
        let inv = sim.get_player_inventory(key).unwrap();
        let main = inv.get_list("main").unwrap();
        assert_eq!(main.get(0).unwrap().count, 999, "capped at the limit");
    }

    #[test]
    fn giveme_without_a_store_refuses_cleanly() {
        let mut sim = FactorySim::new(2);
        // No store for "ghost" (the dispatcher bootstraps before dispatch in
        // production; a missing store must refuse cleanly, never panic).
        let response = dispatch_command_mut(
            &envelope("giveme", "factuanti:coal 1"),
            &context("ghost", "factuanti:coal 1"),
            &mut sim,
        );
        assert!(!response.inventory_mutated);
        let chat = response.chat.expect("a store-less give reports why");
        assert!(chat.contains("inventory unavailable"), "chat: {}", chat);
    }

    #[test]
    fn dispatch_command_mut_refuses_a_read_only_command() {
        let mut sim = FactorySim::new(2);
        // factuanti_tech is read-only: the mutating dispatch must refuse it
        // (the transport routes read-only commands through dispatch_command).
        let response = dispatch_command_mut(
            &envelope("factuanti_tech", ""),
            &context("alice", ""),
            &mut sim,
        );
        assert!(!response.inventory_mutated);
        let chat = response
            .chat
            .expect("a read-only command on the mut path refuses");
        assert!(chat.contains("not mutating"), "chat: {}", chat);
    }

    #[test]
    fn dispatch_command_refuses_a_mutating_command() {
        let sim = FactorySim::new(2);
        // Symmetrically: giveme on the read-only path refuses (it needs the
        // transaction-guarded mutating dispatch).
        let response = dispatch_command(&envelope("giveme", "factuanti:coal 1"), &sim);
        assert!(!response.inventory_mutated);
        let chat = response
            .chat
            .expect("a mutating command on the read path refuses");
        assert!(chat.contains("mutating"), "chat: {}", chat);
    }
}
