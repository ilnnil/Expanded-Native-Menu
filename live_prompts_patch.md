# Live Auto Button-Prompt Switching (No Restart) — Wiring Guide

`prompt_switch.rs` is included in this export. To make `Button Prompts` (`Auto / Xbox / PlayStation / Keyboard`) switch **live without restarting** in any LARP fork, apply these 3 small edits:

### 1. `crates/larp-hle/src/settings.rs`
Re-export `set_prompts_hook`:
```rust
pub use overlay::{OverlaySettings, overlay_boot, set_prompts_hook};
```

### 2. `crates/larp-hle/src/settings/overlay.rs`
Add the live hook and change `SettingId::Prompts` from `Takes::Start` to `Takes::Now`:
```rust
static PROMPTS_HOOK: std::sync::Mutex<Option<fn(u8)>> = std::sync::Mutex::new(None);

pub fn set_prompts_hook(hook: fn(u8)) {
    *PROMPTS_HOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
}
```
In `link(id)`:
```rust
SettingId::Prompts => Link::Kept {
    key: "prompts",
    var: Some("LARP_PROMPTS"),
    values: &["", "xbox", "playstation", "keys"],
    takes: Takes::Now,
},
```
In `apply(...)` under `Link::Kept`:
```rust
let result = values.get(usize::from(v)).map(|_| takes).ok_or(HostError::Rejected)?;
if id == SettingId::Prompts {
    if let Some(hook) = *PROMPTS_HOOK.lock().unwrap_or_else(|e| e.into_inner()) {
        hook(v);
    }
}
Ok(result)
```

### 3. `apps/larp/src/run.rs`
Always install the prompt hook in `Looks::Live(...)` mode (even if booted on `xbox`, `playstation`, or `keys`):
```rust
let initial = prompt_switch::selection(std::env::var("LARP_PROMPTS").ok().as_deref());
let looks = Looks::Live(Box::new(prompt_switch::follow_inputs(
    initial,
    auto_prompt_style(),
)));
larp_hle::settings::set_prompts_hook(prompt_switch::set_live_mode);
```
