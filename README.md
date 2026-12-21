# Native Pause -> Settings PC Tabs (Source-Only Export)

Clean-room Rust implementation of native in-game **Pause -> Settings** integration for Build `1.0.2.1` (zero game binaries, zero assets, zero proprietary files).

## What's Included
- `native_settings.rs`: Complete native Pause -> Settings integration:
  - Inserts **3 dedicated PC tabs** right after stock `DISPLAY` (`#4`):
    `CONTROL SCHEME | CONTROLLER | GAMEPLAY | DISPLAY | PC DISPLAY | GRAPHICS | ADV. GRAPHICS | UI | CAMERA | AUDIO | ACCOUNT`
  - Injects **`Button Prompts`** (`[LIVE]`) as row #1 inside stock `CONTROLLER` (`PC INPUT`) and **`First-Person View`** as row #1 inside stock `GAMEPLAY` (`PC GAMEPLAY`).
  - Adds a live **`Graphics Preset`** selector (`Custom / Performance (Max FPS) / 30+ Lock / 1440p Balanced / High (Stock) / Ultra`) as row #1 at the top of `GRAPHICS`.
  - **44 PC settings** + 1 Preset across clean native sections (fixing descending `sort_order`), Rust-owned `#[repr(C)]` native toggle (`0x21FD_55A2`) & slider (`0xE870_16BD`) widgets with `offset_of!`-verified layouts and custom vtables, lock-free 4-ring `TextTable` (`0xBEBE_xxxx`), and **revert-clears-pending-restart** tracking.
- `prompt_switch.rs`: Live on-the-fly button-prompt switcher (`Auto / Xbox / PlayStation / Keyboard`) backed by an atomic `LIVE_MODE` + debounced input-source hook (zero restart required).
- `live_prompts_patch.md`: Copy-paste wiring guide (3 small edits in `settings.rs`, `settings/overlay.rs`, and `run.rs`) to make live button-prompt switching work in any LARP fork.
- `hooks_excerpt.rs`: The 5 clean detours (`SettingsScreen_FillTabs`, `SettingsScreen_AddCategory`, `SettingsScreen_FillRows`, `SettingsScreen_Update`, `TextDb_Lookup`) with exact RVAs and prologue bytes.

## Hook RVAs (Build `1.0.2.1`)
| Function | RVA | Purpose |
| :--- | :--- | :--- |
| `SettingsScreen_FillTabs` | `0x023A_5590` | Bracket stock tab construction + fallback append |
| `SettingsScreen_AddCategory` | `0x023A_5790` | Capture `CONTROLLER` (#2) & `GAMEPLAY` (#3) IDs; insert 3 PC tabs right after `DISPLAY` (#4) |
| `SettingsScreen_FillRows` | `0x0239_D470` | Populate `PC DISPLAY`, `GRAPHICS`, `ADV. GRAPHICS` + top-row injections in `CONTROLLER` & `GAMEPLAY` |
| `SettingsScreen_Update` | `0x023A_5BF0` | Trigger in-place row & right-pane description refresh (`0x0239_B480`) |
| `TextDb_Lookup` | `0x0375_D280` | Resolve `0xBEBE_xxxx` custom text hashes from lock-free ring buffer |

## Credits
- **Author:** `ilnnil` (Project Solstice)
- **References:** `fxceless/bbc-mods` (`TextDb_Lookup` & pause screen reference), `shrddr/xbox_names` (symbol reference), `larp-more-better` (`OverlaySettings` host bridge).

## License
Licensed under the [MIT License](LICENSE).
