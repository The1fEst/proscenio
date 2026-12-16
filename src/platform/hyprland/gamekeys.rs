use crate::platform::hyprland::workspacekeys::with_block;

const BEGIN_LINE: &str = "-- proscenio game keys";
const END_LINE: &str = "-- end proscenio game keys";
const BLOCK: &str = r#"-- proscenio game keys
pcall(unbind or hl.unbind, "SUPER + G")
hl.bind("SUPER + G", hl.dsp.global("proscenio:gamesToggle"), { description = "Workspace: Toggle games" })
hl.bind("SUPER + ALT + G", hl.dsp.global("proscenio:gameMarkToggle"), { description = "Window: Mark as a game" })
-- end proscenio game keys
"#;

pub fn with_game_keys(text: &str, is_enabled: bool) -> String {
    with_block(text, BEGIN_LINE, END_LINE, is_enabled.then_some(BLOCK))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::hyprland::keybinds;
    use crate::platform::hyprland::lockkeys::with_lock_keys;
    use crate::platform::hyprland::workspacekeys;

    const SHORTCUT: &str = "shortcut(\"Window: Close\", \"SUPER + Q\", false)\n";
    const GAMES_SHORTCUT: &str = "shortcut(\"Workspace: Toggle games\", \"SUPER + Z\", false)\n";

    #[test]
    fn the_block_appears_on_top_with_games_on_and_goes_with_games_off() {
        let on = with_game_keys(&format!("\n{SHORTCUT}"), true);
        assert_eq!(on, format!("{BLOCK}{SHORTCUT}"));
        assert_eq!(with_game_keys(&on, true), on);
        assert_eq!(with_game_keys(&on, false), SHORTCUT);
        assert_eq!(with_game_keys(SHORTCUT, false), SHORTCUT);
        assert_eq!(with_game_keys("", false), "");
        assert_eq!(with_game_keys("", true), BLOCK);
    }

    #[test]
    fn a_file_written_before_the_block_gains_it_once() {
        let old_text = format!("{}{SHORTCUT}", with_lock_keys(""));
        let new_text = with_game_keys(&old_text, true);
        assert_ne!(new_text, old_text);
        assert_eq!(with_game_keys(&new_text, true), new_text);
        assert_eq!(with_game_keys(&new_text, false), old_text);
    }

    #[test]
    fn a_stale_block_is_replaced_where_it_stands() {
        let stale = BLOCK.replace("Toggle games", "Games");
        let text = format!("{SHORTCUT}{stale}hl.env(\"A\", \"b\")\n");
        assert_eq!(
            with_game_keys(&text, true),
            format!("{SHORTCUT}{BLOCK}hl.env(\"A\", \"b\")\n")
        );
    }

    #[test]
    fn a_changed_or_removed_key_survives_the_block_being_rewritten_removed_and_added() {
        let starts = [("DP-1".to_owned(), 1)];
        let removed = "shortcut(\"Window: Mark as a game\", false, false)\n";
        for shortcuts in [GAMES_SHORTCUT, removed] {
            let text = format!("{BLOCK}{shortcuts}");
            assert_eq!(with_game_keys(&text, true), text);
            let off = with_game_keys(&text, false);
            assert_eq!(off, shortcuts);
            assert_eq!(with_game_keys(&off, true), text);
            let with_keys = workspacekeys::with_keys(&with_lock_keys(&text), 5, &starts);
            assert!(with_keys.contains(&format!("{BLOCK}{shortcuts}")));
            assert_eq!(with_game_keys(&with_keys, true), with_keys);
            assert_eq!(with_lock_keys(&with_keys), with_keys);
        }
    }

    #[test]
    fn the_shortcuts_page_changes_a_game_key_below_the_block_and_leaves_the_block_alone() {
        let keys = [Some("SUPER + Z".to_owned()), None];
        let text = keybinds::with_shortcut(BLOCK, "Workspace: Toggle games", Some(&keys));
        assert_eq!(text, format!("{BLOCK}{GAMES_SHORTCUT}"));
        assert_eq!(with_game_keys(&text, true), text);
        assert_eq!(
            keybinds::with_shortcut(&text, "Workspace: Toggle games", None),
            BLOCK
        );
        assert!(keybinds::names(BLOCK).is_empty());
    }

    #[test]
    fn the_block_unbinds_only_the_toggle_key_and_describes_both_binds() {
        let unbinds: Vec<&str> = BLOCK
            .lines()
            .filter(|line| line.contains("unbind"))
            .collect();
        assert_eq!(unbinds, ["pcall(unbind or hl.unbind, \"SUPER + G\")"]);
        for description in ["Workspace: Toggle games", "Window: Mark as a game"] {
            assert!(BLOCK.contains(&format!("description = \"{description}\"")));
        }
    }
}
