//! Native `PC SETTINGS` tab inside the title's own Pause -> Settings screen
//! (`LARP_NATIVE_PAUSE_SETTINGS`, default ON).
//!
//! Exposes the full launcher/PC settings catalog (Upscaling & Frame Gen,
//! Display & Graphics, Memory & VRAM, Controls & HUD, and LARP Engine) as
//! genuine native GTA VI pink On/Off toggles (`0x21FD_55A2`) and multi-choice
//! selectors (`0xE870_16BD`), backed by `larp_hle::settings::OverlaySettings`
//! (`settings.ini` persistence + live frame resets + restart-required notices)
//! and `larp_gpu::engine` lock-free overrides.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_gpu::engine;
use larp_hle::settings::OverlaySettings;
use larp_ingame_ui::settings::Control;
use larp_ingame_ui::{OverlayHost, SettingId, When};

// ============================================================================
// Native Category, Sections, and Settings Plan
// ============================================================================

/// Custom text hash namespace (`0xBEBE_0000..=0xBEBE_0FFF`, disjoint from `0xBEBD_xxxx`).
/// Bit 11 (`0x0800`) flips on every `UI_GEN` update so Scaleform re-fetches updated strings.
const HASH_PREFIX_MASK: u32 = 0xFFFF_F000;
const HASH_PREFIX: u32 = 0xBEBE_0000;
const HASH_GEN_BIT: u32 = 0x0800;
const HASH_SLOT_MASK: u32 = 0x07FF;

const SLOT_TAB_DISPLAY: u32 = 0x0001;
const SLOT_TAB_GRAPHICS: u32 = 0x0002;
const SLOT_TAB_ADV_GRAPHICS: u32 = 0x0003;
const FIRST_DYNAMIC_SLOT: u32 = 0x0010;

/// Three dedicated PC tabs inserted right after stock `DISPLAY` on the `LB / RB` bar.
pub const PC_DISPLAY_CAT: u32 = joaat("LARP_PC_DISPLAY");
pub const PC_GRAPHICS_CAT: u32 = joaat("LARP_PC_GRAPHICS");
pub const PC_ADV_GRAPHICS_CAT: u32 = joaat("LARP_PC_ADV_GRAPHICS");

#[cfg(test)]
pub const PC_DISPLAY_LABEL: u32 = HASH_PREFIX | SLOT_TAB_DISPLAY;
#[cfg(test)]
pub const PC_GRAPHICS_LABEL: u32 = HASH_PREFIX | SLOT_TAB_GRAPHICS;
#[cfg(test)]
pub const PC_ADV_GRAPHICS_LABEL: u32 = HASH_PREFIX | SLOT_TAB_ADV_GRAPHICS;

/// Standard page template hash shared by Display/Gameplay/Camera/Audio/Account tabs.
const STANDARD_TAB_TEMPLATE: u32 = 0xE4DF_46D5;

/// Row identity inside our native PC tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    Setting(SettingId),
    GraphicsPreset,
}

/// Section group shown inside one of the native PC tabs.
struct SectionDef {
    title: &'static str,
    rows: &'static [RowKind],
}

/// One native PC tab on the top `LB / RB` bar.
struct TabDef {
    category: u32,
    label_slot: u32,
    label: &'static str,
    sections: &'static [SectionDef],
}

const PRESET_OPTIONS: &[&str] = &[
    "Custom",
    "Performance (Max FPS)",
    "30+ Lock",
    "1440p Balanced",
    "High (Stock)",
    "Ultra",
];

/// Settings controlled by the `Graphics Preset` selector (indices match `PRESET_OPTIONS[1..]`).
const PRESET_SETTINGS: &[SettingId] = &[
    SettingId::TextureDetail,
    SettingId::SunShadows,
    SettingId::GlobalIllum,
    SettingId::Reflections,
    SettingId::Volumetrics,
    SettingId::WaterQuality,
    SettingId::RtBvh,
    SettingId::RtQuality,
    SettingId::ObjectLod,
    SettingId::GrassLod,
    SettingId::SmallCull,
];

const PRESET_VALUES: [[u8; 11]; 5] = [
    // 1: Performance (Max FPS: 2 levels down, Low all incl. RT, 0.5x LODs, 4.0 cull)
    [2, 0, 0, 0, 0, 0, 0, 0, 1, 1, 4],
    // 2: 30+ Lock (1 level down, Low shadows/GI/vol/RT quality, Med refl/water/RT BVH, 0.75x LODs, 2.0 cull)
    [1, 0, 0, 1, 0, 1, 1, 0, 2, 2, 3],
    // 3: 1440p Balanced (10 GB VRAM: 1 level down, Med GI/vol/RT quality, High shadows/refl/water/RT BVH, 1.0x LODs)
    [1, 2, 1, 2, 1, 2, 2, 1, 3, 3, 2],
    // 4: High (Stock Series X: Full textures, High quality/RT, 1.0x LODs, 1.0 cull)
    [0, 2, 2, 2, 2, 2, 2, 2, 3, 3, 2],
    // 5: Ultra (Full textures, Ultra quality/RT, 1.5x LODs, 0.5 cull)
    [0, 3, 3, 3, 3, 3, 3, 3, 4, 4, 1],
];

const TABS: &[TabDef] = &[
    TabDef {
        category: PC_DISPLAY_CAT,
        label_slot: SLOT_TAB_DISPLAY,
        label: "PC DISPLAY",
        sections: &[
            SectionDef {
                title: "DISPLAY & UPSCALING",
                rows: &[
                    RowKind::Setting(SettingId::Resolution),
                    RowKind::Setting(SettingId::Refresh),
                    RowKind::Setting(SettingId::SyncInterval),
                    RowKind::Setting(SettingId::Upscaler),
                    RowKind::Setting(SettingId::UpscaleQuality),
                    RowKind::Setting(SettingId::RayReconstruction),
                    RowKind::Setting(SettingId::RrMode),
                    RowKind::Setting(SettingId::FrameGen),
                    RowKind::Setting(SettingId::FrameGenerator),
                    RowKind::Setting(SettingId::Reflex),
                ],
            },
            SectionDef {
                title: "HDR & POST",
                rows: &[
                    RowKind::Setting(SettingId::Hdr),
                    RowKind::Setting(SettingId::HdrTonemap),
                    RowKind::Setting(SettingId::HdrPeak),
                    RowKind::Setting(SettingId::Exposure),
                    RowKind::Setting(SettingId::Gamma),
                    RowKind::Setting(SettingId::Sharpening),
                    RowKind::Setting(SettingId::MotionBlur),
                ],
            },
            SectionDef {
                title: "OVERLAY & HUD",
                rows: &[
                    RowKind::Setting(SettingId::PerfHud),
                    RowKind::Setting(SettingId::HudOpacity),
                    RowKind::Setting(SettingId::HudScale),
                    RowKind::Setting(SettingId::ReduceMotion),
                ],
            },
        ],
    },
    TabDef {
        category: PC_GRAPHICS_CAT,
        label_slot: SLOT_TAB_GRAPHICS,
        label: "GRAPHICS",
        sections: &[
            SectionDef {
                title: "QUALITY PRESET",
                rows: &[RowKind::GraphicsPreset],
            },
            SectionDef {
                title: "GRAPHICS QUALITY",
                rows: &[
                    RowKind::Setting(SettingId::TextureDetail),
                    RowKind::Setting(SettingId::SunShadows),
                    RowKind::Setting(SettingId::GlobalIllum),
                    RowKind::Setting(SettingId::Reflections),
                    RowKind::Setting(SettingId::Volumetrics),
                    RowKind::Setting(SettingId::WaterQuality),
                    RowKind::Setting(SettingId::RtBvh),
                    RowKind::Setting(SettingId::RtQuality),
                    RowKind::Setting(SettingId::ObjectLod),
                    RowKind::Setting(SettingId::GrassLod),
                    RowKind::Setting(SettingId::SmallCull),
                ],
            },
        ],
    },
    TabDef {
        category: PC_ADV_GRAPHICS_CAT,
        label_slot: SLOT_TAB_ADV_GRAPHICS,
        label: "ADV. GRAPHICS",
        sections: &[
            SectionDef {
                title: "MEMORY & VRAM",
                rows: &[
                    RowKind::Setting(SettingId::StreamBudget),
                    RowKind::Setting(SettingId::VramLimit),
                    RowKind::Setting(SettingId::PlacementCap),
                    RowKind::Setting(SettingId::ShaderHeap),
                    RowKind::Setting(SettingId::Cvv),
                ],
            },
            SectionDef {
                title: "LARP ENGINE",
                rows: &[
                    RowKind::Setting(SettingId::RtCompaction),
                    RowKind::Setting(SettingId::RtTlasRefit),
                    RowKind::Setting(SettingId::HostOfflockPrep),
                    RowKind::Setting(SettingId::WddmCoalesce),
                    RowKind::Setting(SettingId::SubmitPostOffload),
                ],
            },
        ],
    },
];

/// Native rows injected at the very top of stock `CONTROLLER` (#2) and `GAMEPLAY` (#3) tabs.
const STOCK_CONTROLLER_SECTION: SectionDef = SectionDef {
    title: "PC INPUT",
    rows: &[RowKind::Setting(SettingId::Prompts)],
};
const STOCK_GAMEPLAY_SECTION: SectionDef = SectionDef {
    title: "PC GAMEPLAY",
    rows: &[RowKind::Setting(SettingId::FirstPerson)],
};

/// Total number of `SettingId` options exposed across our PC tabs + stock CONTROLLER/GAMEPLAY injections.
pub const NATIVE_SETTING_COUNT: usize = 44;

static STOCK_CONTROLLER_CAT: AtomicU32 = AtomicU32::new(0);
static STOCK_GAMEPLAY_CAT: AtomicU32 = AtomicU32::new(0);

fn is_pc_tab(category: u32) -> bool {
    TABS.iter().any(|t| t.category == category)
}

fn is_managed_tab(category: u32) -> bool {
    if category == 0 {
        return false;
    }
    is_pc_tab(category)
        || category == STOCK_CONTROLLER_CAT.load(Ordering::Acquire)
        || category == STOCK_GAMEPLAY_CAT.load(Ordering::Acquire)
}

/// The title's JOAAT: lowercased bytes, one-at-a-time.
pub const fn joaat(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut b = bytes[i];
        if b.is_ascii_uppercase() {
            b += b'a' - b'A';
        }
        hash = hash.wrapping_add(b as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

fn engine_key_for(id: SettingId) -> Option<engine::Key> {
    match id {
        SettingId::RtCompaction => Some(engine::Key::RtCompaction),
        SettingId::RtTlasRefit => Some(engine::Key::RtTlasRefit),
        SettingId::HostOfflockPrep => Some(engine::Key::HostOfflockPrep),
        SettingId::WddmCoalesce => Some(engine::Key::WddmCoalesce),
        SettingId::SubmitPostOffload => Some(engine::Key::SubmitPostOffload),
        _ => None,
    }
}

// ============================================================================
// Ring-Buffered Lock-Free Text Table (`0xBEBE_0000..=0xBEBE_0FFF`)
// ============================================================================

const TEXT_SLOTS: usize = 256;
const TEXT_RINGS: usize = 4;
const TEXT_CAP: usize = 320;

struct TextSlot {
    active: AtomicU8,
    bufs: UnsafeCell<[[u8; TEXT_CAP]; TEXT_RINGS]>,
}

impl TextSlot {
    fn new() -> Self {
        Self {
            active: AtomicU8::new(0),
            bufs: UnsafeCell::new([[0u8; TEXT_CAP]; TEXT_RINGS]),
        }
    }
}

struct TextTable {
    slots: Box<[TextSlot]>,
    write_lock: Mutex<()>,
}

// SAFETY: Readers read `bufs[active]` after Acquire load; writers serialize via
// `write_lock` and write exclusively to `bufs[(active + 1) % TEXT_RINGS]` before Release.
unsafe impl Sync for TextTable {}

static TEXTS: OnceLock<&'static TextTable> = OnceLock::new();

fn texts() -> &'static TextTable {
    *TEXTS.get_or_init(|| {
        let mut v = Vec::with_capacity(TEXT_SLOTS);
        for _ in 0..TEXT_SLOTS {
            v.push(TextSlot::new());
        }
        let table: &'static TextTable = Box::leak(Box::new(TextTable {
            slots: v.into_boxed_slice(),
            write_lock: Mutex::new(()),
        }));
        for tab in TABS {
            write_slot(table, tab.label_slot, tab.label);
        }
        table
    })
}

fn write_slot(table: &TextTable, slot_idx: u32, text: &str) {
    let idx = (slot_idx & HASH_SLOT_MASK) as usize;
    if idx >= table.slots.len() {
        return;
    }
    let _guard = table.write_lock.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &table.slots[idx];
    let cur = slot.active.load(Ordering::Relaxed) as usize;
    let next = (cur + 1) % TEXT_RINGS;
    let cleaned: String = text.chars().filter(|&c| c != '\0').collect();
    let mut end = cleaned.len().min(TEXT_CAP - 1);
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    // SAFETY: `write_lock` serializes writers; `next` is not the currently active ring buffer.
    unsafe {
        let dst = &mut (*slot.bufs.get())[next];
        dst[..end].copy_from_slice(&cleaned.as_bytes()[..end]);
        dst[end] = 0;
    }
    slot.active.store(next as u8, Ordering::Release);
}

fn set_text(slot_idx: u32, text: &str) {
    write_slot(texts(), slot_idx, text);
}

/// Resolves any `0xBEBE_xxxx` text hash to its NUL-terminated UTF-8 string pointer
/// for `TextDb_Lookup` (`RVA 0x0375_D280`).
pub fn text_ptr_for_hash(hash: u32) -> Option<*const u8> {
    if (hash & HASH_PREFIX_MASK) != HASH_PREFIX {
        return None;
    }
    let idx = (hash & HASH_SLOT_MASK) as usize;
    let table = texts();
    let slot = table.slots.get(idx)?;
    let ring = slot.active.load(Ordering::Acquire) as usize;
    // SAFETY: `ring < TEXT_RINGS` and the buffer is always NUL-terminated.
    Some(unsafe { (*slot.bufs.get())[ring].as_ptr() })
}

// ============================================================================
// Live Row State & OverlaySettings Bridge
// ============================================================================

#[derive(Clone, Copy)]
struct RowEntry {
    kind: RowKind,
    is_toggle: bool,
    label_slot: u32,
    desc_slot: u32,
    option_count: usize,
}

struct TabLayout {
    section_slots: Vec<u32>,
    /// `(section_index_within_tab, global_row_indices)`
    section_rows: Vec<Vec<usize>>,
}

struct MenuState {
    tabs: Vec<TabLayout>,
    controller_extra: (u32, Vec<usize>),
    gameplay_extra: (u32, Vec<usize>),
    rows: Vec<RowEntry>,
    /// Boot-time value of each `SettingId` (indexed by `id.index()`).
    /// Used to clear `restart_pending` when a `When::Start` setting is reverted back to its boot value.
    initial_values: [u8; 64],
    /// Bitmask of settings modified in-session that require a game restart (`When::Start`).
    restart_pending: u64,
}

static MENU: OnceLock<Mutex<MenuState>> = OnceLock::new();
static UI_GEN: AtomicU32 = AtomicU32::new(1);
static DIRTY: AtomicBool = AtomicBool::new(false);
static SUPPRESS_TOGGLE_CALLBACK: AtomicBool = AtomicBool::new(false);

fn alloc_section_rows(sec: &SectionDef, next: &mut u32, rows: &mut Vec<RowEntry>) -> (u32, Vec<usize>) {
    let s_slot = *next;
    *next += 1;
    set_text(s_slot, sec.title);
    let mut indices = Vec::with_capacity(sec.rows.len());
    for &kind in sec.rows {
        let l_slot = *next;
        let d_slot = *next + 1;
        *next += 2;
        let (is_toggle, option_count) = match kind {
            RowKind::Setting(id) => {
                let spec = id.spec();
                (matches!(spec.control, Control::Toggle), spec.options.len().max(2))
            }
            RowKind::GraphicsPreset => (false, PRESET_OPTIONS.len()),
        };
        let ix = rows.len();
        rows.push(RowEntry {
            kind,
            is_toggle,
            label_slot: l_slot,
            desc_slot: d_slot,
            option_count,
        });
        indices.push(ix);
    }
    (s_slot, indices)
}

fn menu() -> &'static Mutex<MenuState> {
    MENU.get_or_init(|| {
        let mut next = FIRST_DYNAMIC_SLOT;
        let mut tabs = Vec::with_capacity(TABS.len());
        let mut rows = Vec::with_capacity(NATIVE_SETTING_COUNT + 1);
        for tab in TABS {
            let mut section_slots = Vec::with_capacity(tab.sections.len());
            let mut section_rows = Vec::with_capacity(tab.sections.len());
            for sec in tab.sections {
                let (s_slot, indices) = alloc_section_rows(sec, &mut next, &mut rows);
                section_slots.push(s_slot);
                section_rows.push(indices);
            }
            tabs.push(TabLayout { section_slots, section_rows });
        }
        let controller_extra = alloc_section_rows(&STOCK_CONTROLLER_SECTION, &mut next, &mut rows);
        let gameplay_extra = alloc_section_rows(&STOCK_GAMEPLAY_SECTION, &mut next, &mut rows);
        let mut initial_values = [0u8; 64];
        for id in SettingId::ALL {
            let idx = id.index();
            if idx < initial_values.len() {
                initial_values[idx] = read_setting_value(id);
            }
        }
        let state = MenuState {
            tabs,
            controller_extra,
            gameplay_extra,
            rows,
            initial_values,
            restart_pending: 0,
        };
        refresh_all_texts(&state);
        Mutex::new(state)
    })
}

fn current_preset() -> u8 {
    let cur: [u8; 11] = std::array::from_fn(|i| read_setting_value(PRESET_SETTINGS[i]));
    for (idx, preset) in PRESET_VALUES.iter().enumerate() {
        if &cur == preset {
            return (idx + 1) as u8;
        }
    }
    0
}

fn read_setting_value(id: SettingId) -> u8 {
    if let Some(key) = engine_key_for(id)
        && let Some(live) = engine::get(key)
    {
        return u8::from(live);
    }
    let host = OverlaySettings;
    host.current(id).unwrap_or(id.spec().default)
}

fn read_row_value(kind: RowKind) -> u8 {
    match kind {
        RowKind::Setting(id) => read_setting_value(id),
        RowKind::GraphicsPreset => current_preset(),
    }
}

fn is_locked(id: SettingId) -> bool {
    if engine_key_for(id).is_some() {
        return false;
    }
    let host = OverlaySettings;
    host.fixed(id)
}

fn is_row_locked(kind: RowKind) -> bool {
    match kind {
        RowKind::Setting(id) => is_locked(id),
        RowKind::GraphicsPreset => false,
    }
}

fn timing_of(id: SettingId) -> When {
    if engine_key_for(id).is_some() {
        return When::Now;
    }
    let host = OverlaySettings;
    host.timing(id)
}

fn format_row_label(entry: &RowEntry, val: u8) -> String {
    match entry.kind {
        RowKind::GraphicsPreset => {
            let opt = PRESET_OPTIONS.get(val as usize).copied().unwrap_or("Custom");
            format!("Graphics Preset: {opt}")
        }
        RowKind::Setting(id) => {
            let spec = id.spec();
            if entry.is_toggle {
                spec.label.to_owned()
            } else {
                let opt_str = spec.options.get(val as usize).copied().unwrap_or("Custom");
                format!("{}: {}", spec.label, opt_str)
            }
        }
    }
}

fn pending_names(mask: u64) -> String {
    let mut names = Vec::new();
    for id in SettingId::ALL {
        if (mask & (1u64 << id.index())) != 0 {
            names.push(id.spec().label);
        }
    }
    names.join(", ")
}

fn format_row_desc(entry: &RowEntry, restart_pending_mask: u64, locked: bool) -> String {
    match entry.kind {
        RowKind::GraphicsPreset => {
            let mut out = String::from(
                "[LIVE / RESETS FRAME]\nApplies a curated bundle of Graphics Quality & LOD settings immediately and saves to settings.ini.\nSwitch to Custom automatically when individual sliders are adjusted.",
            );
            if restart_pending_mask != 0 {
                let names = pending_names(restart_pending_mask);
                if !names.is_empty() {
                    out.push_str("\nPending restart: ");
                    out.push_str(&names);
                }
            }
            out
        }
        RowKind::Setting(id) => {
            let spec = id.spec();
            let when = timing_of(id);
            let this_pending = (restart_pending_mask & (1u64 << id.index())) != 0;
            let badge = if locked {
                "[LOCKED BY LAUNCH ENV]"
            } else if this_pending {
                "[RESTART REQUIRED - SAVED TO settings.ini]"
            } else {
                match when {
                    When::Now => "[LIVE]",
                    When::Reset => "[RESETS FRAME]",
                    When::Start => "[RESTART REQUIRED]",
                }
            };
            let mut out = if this_pending {
                format!(
                    "{badge}\nChange saved to settings.ini. Restart the game to apply.\n{} {}",
                    spec.blurb[0], spec.blurb[1]
                )
            } else if when == When::Start && !locked {
                format!(
                    "{badge}\n{} {}\nSaves to settings.ini and applies on next launch.",
                    spec.blurb[0], spec.blurb[1]
                )
            } else {
                format!("{badge}\n{} {}", spec.blurb[0], spec.blurb[1])
            };
            if restart_pending_mask != 0 {
                let names = pending_names(restart_pending_mask);
                if !names.is_empty() {
                    out.push_str("\nPending restart: ");
                    out.push_str(&names);
                }
            }
            out
        }
    }
}

fn refresh_row_text(entry: &RowEntry, restart_pending: u64) {
    let val = read_row_value(entry.kind);
    let locked = is_row_locked(entry.kind);
    set_text(entry.label_slot, &format_row_label(entry, val));
    set_text(entry.desc_slot, &format_row_desc(entry, restart_pending, locked));
}

fn refresh_all_texts(state: &MenuState) {
    for entry in &state.rows {
        refresh_row_text(entry, state.restart_pending);
    }
}

fn row_current(ix: usize) -> i32 {
    let guard = menu().lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = guard.rows.get(ix) else { return 0 };
    i32::from(read_row_value(entry.kind))
}

fn row_enabled(ix: usize) -> bool {
    let guard = menu().lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = guard.rows.get(ix) else { return false };
    !is_row_locked(entry.kind)
}

fn row_max(ix: usize) -> i32 {
    let guard = menu().lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = guard.rows.get(ix) else { return 0 };
    entry.option_count.saturating_sub(1) as i32
}

fn apply_one_setting(id: SettingId, clamped: u8) -> When {
    let when = timing_of(id);
    if let Some(key) = engine_key_for(id) {
        engine::set(key, clamped != 0);
    }
    let mut host = OverlaySettings;
    let applied_when = match host.apply_live_setting(id, clamped, when) {
        Ok(w) => w,
        Err(_) => when,
    };
    let _ = host.persist_setting(id, clamped);
    if matches!(id, SettingId::PerfHud | SettingId::HudOpacity | SettingId::ReduceMotion) {
        larp_gpu::overlay::ingame::set_external_setting(id, clamped);
    }
    applied_when
}

fn update_restart_pending(mask: &mut u64, initial_values: &[u8; 64], id: SettingId, new_val: u8, applied_when: When) {
    let idx = id.index();
    let bit = 1u64 << idx;
    if applied_when == When::Start && idx < initial_values.len() && new_val != initial_values[idx] {
        *mask |= bit;
    } else {
        *mask &= !bit;
    }
}

fn row_set(ix: usize, to: i32) {
    let entry = {
        let guard = menu().lock().unwrap_or_else(|e| e.into_inner());
        let Some(&entry) = guard.rows.get(ix) else { return };
        entry
    };
    if is_row_locked(entry.kind) {
        return;
    }
    let max_val = entry.option_count.saturating_sub(1) as i32;
    let clamped = to.clamp(0, max_val) as u8;
    if read_row_value(entry.kind) == clamped {
        return;
    }

    match entry.kind {
        RowKind::GraphicsPreset => {
            if clamped == 0 {
                return;
            }
            let Some(values) = PRESET_VALUES.get((clamped - 1) as usize) else { return };
            let mut results: Vec<(SettingId, u8, When)> = Vec::with_capacity(PRESET_SETTINGS.len());
            for (&id, &val) in PRESET_SETTINGS.iter().zip(values.iter()) {
                if is_locked(id) {
                    continue;
                }
                let applied = apply_one_setting(id, val);
                results.push((id, val, applied));
            }
            tracing::info!(
                preset = PRESET_OPTIONS.get(clamped as usize).copied().unwrap_or("Custom"),
                "native settings: applied Graphics Preset"
            );
            let mut guard = menu().lock().unwrap_or_else(|e| e.into_inner());
            let init = guard.initial_values;
            for (id, val, applied) in results {
                update_restart_pending(&mut guard.restart_pending, &init, id, val, applied);
            }
            refresh_all_texts(&guard);
        }
        RowKind::Setting(id) => {
            let applied_when = apply_one_setting(id, clamped);
            tracing::info!(
                setting = id.spec().label,
                value = clamped,
                when = ?applied_when,
                "native settings: updated PC option"
            );
            let mut guard = menu().lock().unwrap_or_else(|e| e.into_inner());
            let init = guard.initial_values;
            update_restart_pending(&mut guard.restart_pending, &init, id, clamped, applied_when);
            refresh_all_texts(&guard);
        }
    }
    UI_GEN.fetch_add(1, Ordering::Release);
    DIRTY.store(true, Ordering::Release);
}

// ============================================================================
// Title Function RVAs & Native Struct Layouts (Verified on Build 1.0.2.1)
// ============================================================================

const RVA_ADD_CATEGORY: usize = 0x023A_5790;
const RVA_FIND_OR_CREATE_SECTION: usize = 0x0239_E120;
const RVA_VEC_GROW: usize = 0x022B_E480;
const RVA_SORT_AND_COUNT_SECTIONS: usize = 0x0239_E0A0;
const RVA_SET_ROW_COUNT: usize = 0x0230_F020;
const RVA_SET_VISIBLE_ITEM_COUNT: usize = 0x05A0_ECA0;
const RVA_PUSH_BOOL: usize = 0x0239_EEE0;
const RVA_PUSH_I32: usize = 0x023A_38E0;
const RVA_TOGGLE_SYNC_BASE: usize = 0x0239_EEC0;
const RVA_SET_BOOL_FIELD: usize = 0x022D_A9F0;
const RVA_REFRESH_DESCRIPTION: usize = 0x0239_B480;

// Verified stock vtable method RVAs for base CSettingUIItem, Slider (`0x061C_ACA0`), Toggle (`0x061C_5F50`).
const RVA_SLIDER_GET_IFACE: usize = 0x023A_34A0;
const RVA_SLIDER_GET_DESC: usize = 0x0238_1C20;
const RVA_SLIDER_ISA: usize = 0x023A_34D0;
const RVA_SLIDER_RTTI_20: usize = 0x023A_3510;
const RVA_SLIDER_RTTI_28: usize = 0x023A_3530;
const RVA_SLIDER_RTTI_30: usize = 0x022F_BBA0;
const RVA_TOGGLE_GET_IFACE: usize = 0x0239_F880;
const RVA_TOGGLE_GET_DESC: usize = 0x0238_1F50;
const RVA_BASE_ISA: usize = 0x0239_EE10;
const RVA_BASE_RTTI_20: usize = 0x0239_EE40;
const RVA_BASE_RTTI_28: usize = 0x0018_AB70;
const RVA_BASE_RTTI_30: usize = 0x0224_D620;
const RVA_NOOP_RET: usize = 0x0000_4380;
const RVA_RET_ZERO: usize = 0x0000_4810;

// vtable1 (`0x061c5df0`) slots +0x08..+0x20.
const RVA_VT1_GET_LABEL: usize = 0x0239_ECA0;
const RVA_VT1_SLOT2: usize = 0x0042_6320;
const RVA_VT1_SLOT3: usize = 0x0001_CEF0;
const RVA_VT1_SLOT4: usize = 0x0239_ECB0;

// vtable2 (`0x061c5e20`) slots +0x08..+0x40.
const RVA_VT2_GET_DESC: usize = 0x0239_EB80;
const RVA_VT2_SLOT2: usize = 0x0222_1120;
const RVA_VT2_GET_SUBDESC: usize = 0x0239_EB90;

const WIDGET_SLIDER_INT: u32 = 0xE870_16BD;
const WIDGET_TOGGLE_BOOL: u32 = 0x21FD_55A2;
const TOGGLE_BINDING_TAG: u32 = 0x471B_54F1;

const HASH_LABEL: u32 = 0xACEC_22BE;
const HASH_DESC: u32 = 0x2A6B_6DFE;
const HASH_IS_ENABLED: u32 = 0x769B_5CD3;
const HASH_IS_MODIFIED: u32 = 0x654F_7DF1;
const HASH_SLIDER_VALUE: u32 = 0xF4E5_3011;
const HASH_SLIDER_MAX: u32 = 0x2463_6400;
const HASH_SLIDER_VAL_MINUS_MIN: u32 = 0x3DBC_F2F4;
const HASH_SLIDER_MAX_MINUS_MIN: u32 = 0x3790_F4F2;

#[repr(C)]
struct SectionInfo {
    header_gxt_hash: u32,
    sort_order: u32,
}

#[repr(C)]
struct Section {
    cap: u32,
    count: u32,
    items: *mut *mut c_void,
    header_hash: u32,
    sort_order: u32,
    has_visible: u8,
    _pad: [u8; 7],
}

#[repr(C)]
struct NativeSliderItem {
    vtable0: *const [usize; 10],
    vtable1: *const [usize; 5],
    vtable2: *const [usize; 9],
    sort_order: u32,
    label_hash: u32,
    desc_hash: u32,
    disabled_reason_hash: u32,
    pad_28: u32,
    extra_hash: u32,
    sub_desc_hash: u32,
    widget_type: u32,
    vis_state: u8,
    is_enabled: u8,
    is_modified: u8,
    _pad3b: [u8; 5],
    _reserved40: [u8; 0x20],
    iface_vtable: *const [usize; 2],
    value: i32,
    min: i32,
    max: i32,
    step: i32,
    value_minus_min: i32,
    max_minus_min: i32,
    // Trailing Rust-owned metadata (strictly past the engine's 0x80-byte slider).
    row_ix: u32,
    last_gen: u32,
    env_locked: u8,
    _pad_end: [u8; 3],
}

#[repr(C)]
struct NativeToggleItem {
    vtable0: *const [usize; 10],
    vtable1: *const [usize; 5],
    vtable2: *const [usize; 9],
    sort_order: u32,
    label_hash: u32,
    desc_hash: u32,
    disabled_reason_hash: u32,
    pad_28: u32,
    extra_hash: u32,
    sub_desc_hash: u32,
    widget_type: u32,
    vis_state: u8,
    is_enabled: u8,
    is_modified: u8,
    _pad3b: [u8; 5],
    flags_40: [u8; 8],
    iface_vtable: *const [usize; 2],
    toggle_tag: u32,
    bool_value: u8,
    _pad55: [u8; 3],
    // Trailing Rust-owned metadata (strictly past the engine's 0x58-byte toggle).
    row_ix: u32,
    last_gen: u32,
    env_locked: u8,
    _pad_end: [u8; 3],
}

const _: () = {
    assert!(std::mem::size_of::<SectionInfo>() == 0x08);
    assert!(std::mem::size_of::<Section>() == 0x20);
    assert!(offset_of!(Section, count) == 0x04);
    assert!(offset_of!(Section, items) == 0x08);
    assert!(offset_of!(Section, header_hash) == 0x10);
    assert!(offset_of!(Section, has_visible) == 0x18);

    assert!(offset_of!(NativeSliderItem, vtable0) == 0x00);
    assert!(offset_of!(NativeSliderItem, vtable1) == 0x08);
    assert!(offset_of!(NativeSliderItem, vtable2) == 0x10);
    assert!(offset_of!(NativeSliderItem, label_hash) == 0x1C);
    assert!(offset_of!(NativeSliderItem, desc_hash) == 0x20);
    assert!(offset_of!(NativeSliderItem, widget_type) == 0x34);
    assert!(offset_of!(NativeSliderItem, vis_state) == 0x38);
    assert!(offset_of!(NativeSliderItem, is_enabled) == 0x39);
    assert!(offset_of!(NativeSliderItem, is_modified) == 0x3A);
    assert!(offset_of!(NativeSliderItem, iface_vtable) == 0x60);
    assert!(offset_of!(NativeSliderItem, value) == 0x68);
    assert!(offset_of!(NativeSliderItem, max) == 0x70);
    assert!(offset_of!(NativeSliderItem, value_minus_min) == 0x78);
    assert!(offset_of!(NativeSliderItem, max_minus_min) == 0x7C);
    assert!(offset_of!(NativeSliderItem, row_ix) == 0x80);

    assert!(offset_of!(NativeToggleItem, vtable0) == 0x00);
    assert!(offset_of!(NativeToggleItem, vtable1) == 0x08);
    assert!(offset_of!(NativeToggleItem, vtable2) == 0x10);
    assert!(offset_of!(NativeToggleItem, label_hash) == 0x1C);
    assert!(offset_of!(NativeToggleItem, desc_hash) == 0x20);
    assert!(offset_of!(NativeToggleItem, widget_type) == 0x34);
    assert!(offset_of!(NativeToggleItem, vis_state) == 0x38);
    assert!(offset_of!(NativeToggleItem, is_enabled) == 0x39);
    assert!(offset_of!(NativeToggleItem, is_modified) == 0x3A);
    assert!(offset_of!(NativeToggleItem, iface_vtable) == 0x48);
    assert!(offset_of!(NativeToggleItem, toggle_tag) == 0x50);
    assert!(offset_of!(NativeToggleItem, bool_value) == 0x54);
    assert!(offset_of!(NativeToggleItem, row_ix) == 0x58);
};

// ============================================================================
// Runtime-Initialized Custom Vtables (Rust-Owned Deleting Destructors)
// ============================================================================

struct Vtables {
    slider_vt0: [usize; 10],
    slider_vt1: [usize; 5],
    slider_vt2: [usize; 9],
    slider_iface: [usize; 2],
    toggle_vt0: [usize; 10],
    toggle_vt1: [usize; 5],
    toggle_vt2: [usize; 9],
    toggle_iface: [usize; 2],
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static VTABLES: OnceLock<Vtables> = OnceLock::new();

fn build_vtables(base: usize) -> Vtables {
    Vtables {
        slider_vt0: [
            slider_dtor as *const () as usize,
            base + RVA_SLIDER_GET_IFACE,
            base + RVA_SLIDER_GET_DESC,
            base + RVA_SLIDER_ISA,
            base + RVA_SLIDER_RTTI_20,
            base + RVA_SLIDER_RTTI_28,
            base + RVA_SLIDER_RTTI_30,
            slider_init as *const () as usize,
            slider_vis as *const () as usize,
            slider_sync as *const () as usize,
        ],
        slider_vt1: [
            slider_dtor_adj8 as *const () as usize,
            base + RVA_VT1_GET_LABEL,
            base + RVA_VT1_SLOT2,
            base + RVA_VT1_SLOT3,
            base + RVA_VT1_SLOT4,
        ],
        slider_vt2: [
            slider_dtor_adj16 as *const () as usize,
            base + RVA_VT2_GET_DESC,
            base + RVA_VT2_SLOT2,
            base + RVA_VT2_GET_SUBDESC,
            base + RVA_VT2_SLOT2,
            base + RVA_RET_ZERO,
            base + RVA_NOOP_RET,
            base + RVA_RET_ZERO,
            base + RVA_NOOP_RET,
        ],
        slider_iface: [
            slider_dtor_adj96 as *const () as usize,
            slider_on_apply as *const () as usize,
        ],
        toggle_vt0: [
            toggle_dtor as *const () as usize,
            base + RVA_TOGGLE_GET_IFACE,
            base + RVA_TOGGLE_GET_DESC,
            base + RVA_BASE_ISA,
            base + RVA_BASE_RTTI_20,
            base + RVA_BASE_RTTI_28,
            base + RVA_BASE_RTTI_30,
            base + RVA_NOOP_RET,
            toggle_vis as *const () as usize,
            toggle_sync as *const () as usize,
        ],
        toggle_vt1: [
            toggle_dtor_adj8 as *const () as usize,
            base + RVA_VT1_GET_LABEL,
            base + RVA_VT1_SLOT2,
            base + RVA_VT1_SLOT3,
            base + RVA_VT1_SLOT4,
        ],
        toggle_vt2: [
            toggle_dtor_adj16 as *const () as usize,
            base + RVA_VT2_GET_DESC,
            base + RVA_VT2_SLOT2,
            base + RVA_VT2_GET_SUBDESC,
            base + RVA_VT2_SLOT2,
            base + RVA_RET_ZERO,
            base + RVA_NOOP_RET,
            base + RVA_RET_ZERO,
            base + RVA_NOOP_RET,
        ],
        toggle_iface: [
            toggle_dtor_adj72 as *const () as usize,
            toggle_on_change as *const () as usize,
        ],
    }
}

// ============================================================================
// Virtual Method Implementations (Slider & Toggle)
// ============================================================================

unsafe fn sync_text_hashes(
    base: usize,
    last_gen: *mut u32,
    label_hash: *mut u32,
    desc_hash: *mut u32,
    binding_path: *mut c_void,
) -> bool {
    let cur_gen = UI_GEN.load(Ordering::Acquire);
    unsafe {
        if *last_gen == cur_gen {
            return false;
        }
        *last_gen = cur_gen;
        let new_label = (*label_hash) ^ HASH_GEN_BIT;
        let new_desc = (*desc_hash) ^ HASH_GEN_BIT;
        if !binding_path.is_null() {
            type PushU32 = unsafe extern "system" fn(*mut u32, u32, *mut c_void, u32);
            let push_u32: PushU32 = std::mem::transmute(base + RVA_PUSH_I32);
            push_u32(label_hash, new_label, binding_path, HASH_LABEL);
            push_u32(desc_hash, new_desc, binding_path, HASH_DESC);
        }
        if *label_hash != new_label {
            *label_hash = new_label;
        }
        if *desc_hash != new_desc {
            *desc_hash = new_desc;
        }
    }
    true
}

unsafe fn push_i32_notifying(
    push_i32: unsafe extern "system" fn(*mut i32, i32, *mut c_void, u32),
    field: *mut i32,
    desired: i32,
    binding_path: *mut c_void,
    hash: u32,
    force: bool,
) {
    unsafe {
        if force && *field == desired {
            *field = desired.wrapping_sub(1);
        }
        push_i32(field, desired, binding_path, hash);
        if *field != desired {
            *field = desired;
        }
    }
}

unsafe extern "system" fn slider_dtor(this: *mut NativeSliderItem, flags: u32) -> *mut c_void {
    if !this.is_null() && (flags & 1) != 0 {
        unsafe { drop(Box::from_raw(this)) };
    }
    this.cast()
}

unsafe extern "system" fn slider_dtor_adj8(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { slider_dtor(sub.cast::<u8>().sub(0x08).cast(), flags) }
}

unsafe extern "system" fn slider_dtor_adj16(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { slider_dtor(sub.cast::<u8>().sub(0x10).cast(), flags) }
}

unsafe extern "system" fn slider_dtor_adj96(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { slider_dtor(sub.cast::<u8>().sub(0x60).cast(), flags) }
}

unsafe extern "system" fn slider_init(this: *mut NativeSliderItem) {
    if this.is_null() {
        return;
    }
    unsafe {
        let min = (*this).min;
        let max = (*this).max;
        let val = row_current((*this).row_ix as usize).clamp(min, max);
        (*this).value = val;
        (*this).value_minus_min = val - min;
        (*this).max_minus_min = (max - min).max(1);
        (*this).is_enabled = u8::from((*this).env_locked == 0);
        (*this).is_modified = u8::from(val != 0);
    }
}

unsafe extern "system" fn slider_vis(this: *mut NativeSliderItem) -> u8 {
    if this.is_null() {
        return 0;
    }
    unsafe {
        let locked = u8::from(!row_enabled((*this).row_ix as usize));
        (*this).env_locked = locked;
        (*this).vis_state = locked;
    }
    1
}

unsafe extern "system" fn slider_sync(this: *mut NativeSliderItem, binding_path: *mut c_void) {
    if this.is_null() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    type PushBool = unsafe extern "system" fn(*mut u8, u8, *mut c_void, u32);
    type PushI32 = unsafe extern "system" fn(*mut i32, i32, *mut c_void, u32);
    let push_bool: PushBool = unsafe { std::mem::transmute(base + RVA_PUSH_BOOL) };
    let push_i32: PushI32 = unsafe { std::mem::transmute(base + RVA_PUSH_I32) };

    unsafe {
        let gen_changed = sync_text_hashes(
            base,
            std::ptr::addr_of_mut!((*this).last_gen),
            std::ptr::addr_of_mut!((*this).label_hash),
            std::ptr::addr_of_mut!((*this).desc_hash),
            binding_path,
        );
        let min = (*this).min;
        let max = row_max((*this).row_ix as usize).max(min);
        let val = row_current((*this).row_ix as usize).clamp(min, max);
        let enabled = u8::from((*this).vis_state != 1);
        let modified = u8::from(val != 0 && (*this).env_locked == 0);

        push_bool(std::ptr::addr_of_mut!((*this).is_modified), modified, binding_path, HASH_IS_MODIFIED);
        push_bool(std::ptr::addr_of_mut!((*this).is_enabled), enabled, binding_path, HASH_IS_ENABLED);
        push_i32(std::ptr::addr_of_mut!((*this).max), max, binding_path, HASH_SLIDER_MAX);
        push_i32_notifying(push_i32, std::ptr::addr_of_mut!((*this).value), val, binding_path, HASH_SLIDER_VALUE, gen_changed);
        push_i32_notifying(
            push_i32,
            std::ptr::addr_of_mut!((*this).value_minus_min),
            val - min,
            binding_path,
            HASH_SLIDER_VAL_MINUS_MIN,
            gen_changed,
        );
        push_i32(
            std::ptr::addr_of_mut!((*this).max_minus_min),
            (max - min).max(1),
            binding_path,
            HASH_SLIDER_MAX_MINUS_MIN,
        );
    }
}

unsafe extern "system" fn slider_on_apply(iface_ptr: *mut c_void) {
    if iface_ptr.is_null() {
        return;
    }
    unsafe {
        let this = iface_ptr.cast::<u8>().sub(0x60).cast::<NativeSliderItem>();
        if (*this).env_locked != 0 {
            return;
        }
        let val = (*this).value.clamp((*this).min, (*this).max);
        row_set((*this).row_ix as usize, val);
    }
}

unsafe extern "system" fn toggle_dtor(this: *mut NativeToggleItem, flags: u32) -> *mut c_void {
    if !this.is_null() && (flags & 1) != 0 {
        unsafe { drop(Box::from_raw(this)) };
    }
    this.cast()
}

unsafe extern "system" fn toggle_dtor_adj8(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { toggle_dtor(sub.cast::<u8>().sub(0x08).cast(), flags) }
}

unsafe extern "system" fn toggle_dtor_adj16(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { toggle_dtor(sub.cast::<u8>().sub(0x10).cast(), flags) }
}

unsafe extern "system" fn toggle_dtor_adj72(sub: *mut c_void, flags: u32) -> *mut c_void {
    if sub.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { toggle_dtor(sub.cast::<u8>().sub(0x48).cast(), flags) }
}

unsafe extern "system" fn toggle_vis(this: *mut NativeToggleItem) -> u8 {
    if this.is_null() {
        return 0;
    }
    unsafe {
        let locked = u8::from(!row_enabled((*this).row_ix as usize));
        (*this).env_locked = locked;
        (*this).vis_state = locked;
    }
    1
}

unsafe fn set_toggle_bool_notifying(this: *mut NativeToggleItem, desired: u8) {
    unsafe {
        if (*this).bool_value == desired {
            return;
        }
        let base = BASE.load(Ordering::Acquire);
        if base == 0 {
            (*this).bool_value = desired;
            return;
        }
        type SetBoolField = unsafe extern "system" fn(*mut u8, u8, u32);
        let set_bool: SetBoolField = std::mem::transmute(base + RVA_SET_BOOL_FIELD);
        let prev = SUPPRESS_TOGGLE_CALLBACK.swap(true, Ordering::AcqRel);
        set_bool(std::ptr::addr_of_mut!((*this).bool_value), desired, 0);
        SUPPRESS_TOGGLE_CALLBACK.store(prev, Ordering::Release);
    }
}

unsafe extern "system" fn toggle_sync(this: *mut NativeToggleItem, binding_path: *mut c_void) {
    if this.is_null() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    type ToggleSyncBase = unsafe extern "system" fn(*mut NativeToggleItem, *mut c_void);
    type PushBool = unsafe extern "system" fn(*mut u8, u8, *mut c_void, u32);
    let sync_base: ToggleSyncBase = unsafe { std::mem::transmute(base + RVA_TOGGLE_SYNC_BASE) };
    let push_bool: PushBool = unsafe { std::mem::transmute(base + RVA_PUSH_BOOL) };

    unsafe {
        sync_text_hashes(
            base,
            std::ptr::addr_of_mut!((*this).last_gen),
            std::ptr::addr_of_mut!((*this).label_hash),
            std::ptr::addr_of_mut!((*this).desc_hash),
            binding_path,
        );
        let desired_bool = u8::from(row_current((*this).row_ix as usize) != 0);
        set_toggle_bool_notifying(this, desired_bool);
        sync_base(this, binding_path);
        push_bool(std::ptr::addr_of_mut!((*this).is_modified), 0, binding_path, HASH_IS_MODIFIED);
    }
}

unsafe extern "system" fn toggle_on_change(
    iface_ptr: *mut c_void,
    _rdx: usize,
    _r8: usize,
    field_ptr: *mut c_void,
) {
    if iface_ptr.is_null() || SUPPRESS_TOGGLE_CALLBACK.load(Ordering::Acquire) {
        return;
    }
    let expected_field = unsafe { iface_ptr.cast::<u8>().add(0x0C).cast::<c_void>() };
    if field_ptr != expected_field {
        return;
    }
    unsafe {
        let this = iface_ptr.cast::<u8>().sub(0x48).cast::<NativeToggleItem>();
        if (*this).env_locked != 0 {
            return;
        }
        let new_val = i32::from((*this).bool_value != 0);
        row_set((*this).row_ix as usize, new_val);
    }
}

// ============================================================================
// Item & Section Builders + Hook Entrypoints
// ============================================================================

fn alloc_slider(
    vt: &'static Vtables,
    sort_order: u32,
    row_ix: usize,
    choice_count: usize,
    label_hash: u32,
    desc_hash: u32,
    env_locked: bool,
) -> *mut c_void {
    let max_val = choice_count.saturating_sub(1).min(i32::MAX as usize) as i32;
    let val = row_current(row_ix).clamp(0, max_val);
    let item = Box::new(NativeSliderItem {
        vtable0: &vt.slider_vt0,
        vtable1: &vt.slider_vt1,
        vtable2: &vt.slider_vt2,
        sort_order,
        label_hash,
        desc_hash,
        disabled_reason_hash: 0,
        pad_28: 0,
        extra_hash: 0,
        sub_desc_hash: 0,
        widget_type: WIDGET_SLIDER_INT,
        vis_state: u8::from(env_locked),
        is_enabled: u8::from(!env_locked),
        is_modified: 0,
        _pad3b: [0; 5],
        _reserved40: [0; 0x20],
        iface_vtable: &vt.slider_iface,
        value: val,
        min: 0,
        max: max_val,
        step: 1,
        value_minus_min: val,
        max_minus_min: max_val.max(1),
        row_ix: row_ix as u32,
        last_gen: UI_GEN.load(Ordering::Acquire),
        env_locked: u8::from(env_locked),
        _pad_end: [0; 3],
    });
    Box::into_raw(item).cast()
}

fn alloc_toggle(
    vt: &'static Vtables,
    sort_order: u32,
    row_ix: usize,
    label_hash: u32,
    desc_hash: u32,
    initial_bool: bool,
    env_locked: bool,
) -> *mut c_void {
    let item = Box::new(NativeToggleItem {
        vtable0: &vt.toggle_vt0,
        vtable1: &vt.toggle_vt1,
        vtable2: &vt.toggle_vt2,
        sort_order,
        label_hash,
        desc_hash,
        disabled_reason_hash: 0,
        pad_28: 0,
        extra_hash: 0,
        sub_desc_hash: 0,
        widget_type: WIDGET_TOGGLE_BOOL,
        vis_state: u8::from(env_locked),
        is_enabled: u8::from(!env_locked),
        is_modified: 0,
        _pad3b: [0; 5],
        flags_40: [0; 8],
        iface_vtable: &vt.toggle_iface,
        toggle_tag: TOGGLE_BINDING_TAG,
        bool_value: u8::from(initial_bool),
        _pad55: [0; 3],
        row_ix: row_ix as u32,
        last_gen: UI_GEN.load(Ordering::Acquire),
        env_locked: u8::from(env_locked),
        _pad_end: [0; 3],
    });
    Box::into_raw(item).cast()
}

unsafe fn push_item_to_section(base: usize, section: *mut Section, item: *mut c_void) {
    if section.is_null() || item.is_null() {
        return;
    }
    type VecGrow = unsafe extern "system" fn(*mut Section, u32);
    type InitFn = unsafe extern "system" fn(*mut c_void);
    type VisFn = unsafe extern "system" fn(*mut c_void) -> u8;

    unsafe {
        let count = (*section).count;
        let cap = (*section).cap;
        if count == cap {
            let new_cap = if cap == 0 { 8 } else { cap.saturating_mul(2) };
            let grow: VecGrow = std::mem::transmute(base + RVA_VEC_GROW);
            grow(section, new_cap);
        }
        let items = (*section).items;
        let cur_count = (*section).count;
        let cur_cap = (*section).cap;
        if items.is_null() || cur_count >= cur_cap {
            let vt0 = *(item as *const *const usize);
            let dtor: unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void = std::mem::transmute(*vt0);
            dtor(item, 1);
            return;
        }
        let vt0 = *(item as *const *const usize);
        let init_fn: InitFn = std::mem::transmute(*vt0.add(7));
        let vis_fn: VisFn = std::mem::transmute(*vt0.add(8));
        init_fn(item);
        let _ = vis_fn(item);
        items.add(cur_count as usize).write(item);
        (*section).count = cur_count + 1;
    }
}

/// Logs a category the first time the title's row builder shows it.
pub fn observed(category: u32) {
    static SEEN: [AtomicU32; 10] = [const { AtomicU32::new(0) }; 10];
    if category == 0 {
        return;
    }
    for slot in &SEEN {
        let seen = slot.load(Ordering::Relaxed);
        if seen == category {
            return;
        }
        if seen == 0 && slot.compare_exchange(0, category, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            tracing::info!(category = format_args!("0x{category:08X}"), "native settings: FillRows category");
            return;
        }
    }
}

/// Tells the injection where the title image is (`hooks::native_pause`).
pub fn installed(base: usize) {
    BASE.store(base, Ordering::Release);
    let _ = VTABLES.get_or_init(|| build_vtables(base));
    let _ = texts();
}

static IN_FILL_TABS: AtomicBool = AtomicBool::new(false);
static FILL_TABS_SEEN: AtomicU32 = AtomicU32::new(0);
static PC_TABS_INSERTED: AtomicBool = AtomicBool::new(false);

/// Marks the start of `SettingsScreen_FillTabs` so `on_category_added` can insert
/// our 3 PC tabs immediately after stock `DISPLAY` (tab #3).
pub fn begin_fill_tabs() {
    FILL_TABS_SEEN.store(0, Ordering::Release);
    PC_TABS_INSERTED.store(false, Ordering::Release);
    IN_FILL_TABS.store(true, Ordering::Release);
}

unsafe fn insert_pc_tabs(
    screen: *mut u8,
    add_category: unsafe extern "win64" fn(*mut u8, *const u32, u32, u32, u32) -> u64,
    where_label: &str,
) {
    let _ = texts();
    for tab in TABS {
        let cat_id = tab.category;
        let label = HASH_PREFIX | tab.label_slot;
        unsafe { add_category(screen, &cat_id, label, label, STANDARD_TAB_TEMPLATE) };
    }
    tracing::info!(
        placement = where_label,
        tabs = TABS.len(),
        "native settings: added PC DISPLAY / GRAPHICS / ADV. GRAPHICS tabs"
    );
}

/// Runs right after each stock `SettingsScreen_AddCategory` call during `FillTabs`.
/// Stock order is `1: CONTROL SCHEME, 2: CONTROLLER, 3: GAMEPLAY, 4: DISPLAY` ->
/// capture #2 (`CONTROLLER`) and #3 (`GAMEPLAY`), and insert our 3 PC tabs right after #4 (`DISPLAY`).
pub unsafe fn on_category_added(
    screen: *mut u8,
    cat_ptr: *const u32,
    original: unsafe extern "win64" fn(*mut u8, *const u32, u32, u32, u32) -> u64,
) {
    if !IN_FILL_TABS.load(Ordering::Acquire) || PC_TABS_INSERTED.load(Ordering::Acquire) {
        return;
    }
    let count = FILL_TABS_SEEN.fetch_add(1, Ordering::AcqRel) + 1;
    let cat = if !cat_ptr.is_null() { unsafe { cat_ptr.read() } } else { 0 };
    if count == 2 && cat != 0 {
        STOCK_CONTROLLER_CAT.store(cat, Ordering::Release);
    } else if count == 3 && cat != 0 {
        STOCK_GAMEPLAY_CAT.store(cat, Ordering::Release);
    }
    if count == 4 && !PC_TABS_INSERTED.swap(true, Ordering::AcqRel) {
        unsafe { insert_pc_tabs(screen, original, "after DISPLAY (#4)") };
    }
}

/// Runs after `SettingsScreen_FillTabs(screen)` returns; appends our 3 tabs as a fallback
/// if `AddCategory` wasn't hooked or fewer than 3 stock tabs were present.
pub unsafe fn end_fill_tabs(screen: *mut u8, add_category_trampoline: usize) {
    IN_FILL_TABS.store(false, Ordering::Release);
    if screen.is_null() || PC_TABS_INSERTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let fn_addr = if add_category_trampoline != 0 {
        add_category_trampoline
    } else {
        let base = BASE.load(Ordering::Acquire);
        if base == 0 {
            return;
        }
        base + RVA_ADD_CATEGORY
    };
    let add_category: unsafe extern "win64" fn(*mut u8, *const u32, u32, u32, u32) -> u64 =
        unsafe { std::mem::transmute(fn_addr) };
    unsafe { insert_pc_tabs(screen, add_category, "fallback append") };
}

/// After `SettingsScreen_FillRows(page_model, category)`: populates our 3 PC tabs
/// (`PC DISPLAY`, `GRAPHICS`, `ADV. GRAPHICS`) and injects `Button Prompts` at the top of
/// stock `CONTROLLER` + `First-Person View` at the top of stock `GAMEPLAY`.
pub unsafe fn filled(page_model: *mut u8, category: u32) {
    if page_model.is_null() || category == 0 {
        return;
    }
    let pc_tab_idx = TABS.iter().position(|t| t.category == category);
    let is_stock_controller = pc_tab_idx.is_none() && category == STOCK_CONTROLLER_CAT.load(Ordering::Acquire);
    let is_stock_gameplay = pc_tab_idx.is_none() && category == STOCK_GAMEPLAY_CAT.load(Ordering::Acquire);
    if pc_tab_idx.is_none() && !is_stock_controller && !is_stock_gameplay {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let vt = VTABLES.get_or_init(|| build_vtables(base));

    // Refresh every label and description from live OverlaySettings / engine state.
    // Note: `sort_and_count_sections` sorts `sort_order` in DESCENDING order (higher = higher on page).
    let (tab_label, plan): (&str, Vec<(u32, u32, Vec<(usize, RowEntry)>)>) = {
        let guard = menu().lock().unwrap_or_else(|e| e.into_inner());
        refresh_all_texts(&guard);
        if let Some(tab_idx) = pc_tab_idx {
            let layout = &guard.tabs[tab_idx];
            let sec_count = layout.section_slots.len();
            let mut out = Vec::with_capacity(sec_count);
            for (sec_idx, &s_slot) in layout.section_slots.iter().enumerate() {
                let mut entries = Vec::with_capacity(layout.section_rows[sec_idx].len());
                for &row_ix in &layout.section_rows[sec_idx] {
                    entries.push((row_ix, guard.rows[row_ix]));
                }
                let sort_order = (sec_count - 1 - sec_idx) as u32;
                out.push((s_slot, sort_order, entries));
            }
            (TABS[tab_idx].label, out)
        } else if is_stock_controller {
            let (s_slot, ref row_indices) = guard.controller_extra;
            let entries = row_indices.iter().map(|&ix| (ix, guard.rows[ix])).collect();
            ("CONTROLLER (PC INPUT)", vec![(s_slot, 10_000, entries)])
        } else {
            let (s_slot, ref row_indices) = guard.gameplay_extra;
            let entries = row_indices.iter().map(|&ix| (ix, guard.rows[ix])).collect();
            ("GAMEPLAY (PC GAMEPLAY)", vec![(s_slot, 10_000, entries)])
        }
    };

    let find_or_create: unsafe extern "system" fn(*mut u8, *const SectionInfo) -> *mut Section =
        unsafe { std::mem::transmute(base + RVA_FIND_OR_CREATE_SECTION) };
    let sort_and_count: unsafe extern "system" fn(*mut u8, *mut u32) -> u32 =
        unsafe { std::mem::transmute(base + RVA_SORT_AND_COUNT_SECTIONS) };
    let set_row_count: unsafe extern "system" fn(*mut u8, u32) =
        unsafe { std::mem::transmute(base + RVA_SET_ROW_COUNT) };
    let set_visible_count: unsafe extern "system" fn(*mut u8, u32, u32) =
        unsafe { std::mem::transmute(base + RVA_SET_VISIBLE_ITEM_COUNT) };

    for (title_slot, sort_order, entries) in plan {
        let info = SectionInfo {
            header_gxt_hash: HASH_PREFIX | title_slot,
            sort_order,
        };
        let sec = unsafe { find_or_create(page_model, &info) };
        if sec.is_null() {
            continue;
        }
        let last = entries.len().saturating_sub(1);
        for (n, (row_ix, entry)) in entries.into_iter().enumerate() {
            let label = HASH_PREFIX | entry.label_slot;
            let desc = HASH_PREFIX | entry.desc_slot;
            let item_order = (last - n) as u32;
            let locked = is_row_locked(entry.kind);
            let item = if entry.is_toggle {
                alloc_toggle(vt, item_order, row_ix, label, desc, read_row_value(entry.kind) != 0, locked)
            } else {
                alloc_slider(vt, item_order, row_ix, entry.option_count, label, desc, locked)
            };
            unsafe { push_item_to_section(base, sec, item) };
        }
    }

    let mut visible_items = 0u32;
    let total_rows = unsafe { sort_and_count(page_model, &mut visible_items) };
    let row_count = if total_rows >= 2 { total_rows - 1 } else { total_rows };
    unsafe {
        set_row_count(page_model, row_count);
        set_visible_count(page_model.add(0x228), visible_items, 0);
    }
    tracing::info!(
        tab = tab_label,
        category = format_args!("0x{category:08X}"),
        row_count,
        visible_items,
        "native settings: finalized tab"
    );
}

/// Runs before `SettingsScreen_Update(screen)` to trigger item & description refresh
/// whenever any managed PC or stock-injected option changed.
pub unsafe fn before_screen_update(screen: *mut c_void) -> bool {
    if screen.is_null() || !DIRTY.swap(false, Ordering::AcqRel) {
        return false;
    }
    let page_model = screen as usize + 0x1008;
    let current_cat = unsafe { *((page_model + 0x22C) as *const u32) };
    if !is_managed_tab(current_cat) {
        return false;
    }
    unsafe {
        *((page_model + 0x230) as *mut u8) = 1;
        *((screen as usize + 0x1B8C) as *mut u8) = 1;
    }
    true
}

/// Runs right after `SettingsScreen_Update(screen)` when `before_screen_update` returned true.
pub unsafe fn after_screen_update(screen: *mut c_void) {
    if screen.is_null() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    type RefreshDesc = unsafe extern "system" fn(*mut c_void);
    let refresh: RefreshDesc = unsafe { std::mem::transmute(base + RVA_REFRESH_DESCRIPTION) };
    unsafe { refresh(screen) };
}

/// `LARP_NATIVE_PAUSE_SETTINGS` (default ON, `=0` disables the injection).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("LARP_NATIVE_PAUSE_SETTINGS")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref(),
            Ok("0" | "off" | "false" | "no")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn joaat_matches_the_title() {
        assert_eq!(joaat("pause_menu"), 0x01c4_6ad2);
        assert_eq!(joaat("PAUSE_MENU"), joaat("pause_menu"));
    }

    #[test]
    fn tabs_cover_expected_setting_count_without_duplicates() {
        let mut seen = Vec::new();
        let mut preset_count = 0usize;
        for tab in TABS {
            for sec in tab.sections {
                for &kind in sec.rows {
                    match kind {
                        RowKind::Setting(id) => {
                            assert!(!seen.contains(&id), "duplicate setting {id:?}");
                            seen.push(id);
                        }
                        RowKind::GraphicsPreset => preset_count += 1,
                    }
                }
            }
        }
        for sec in [&STOCK_CONTROLLER_SECTION, &STOCK_GAMEPLAY_SECTION] {
            for &kind in sec.rows {
                if let RowKind::Setting(id) = kind {
                    assert!(!seen.contains(&id), "duplicate setting {id:?}");
                    seen.push(id);
                }
            }
        }
        assert_eq!(seen.len(), NATIVE_SETTING_COUNT);
        assert_eq!(preset_count, 1);
    }

    #[test]
    fn text_table_serves_all_tabs_sections_and_rows() {
        let guard = menu().lock().unwrap();
        let expected_tabs = [
            (PC_DISPLAY_LABEL, "PC DISPLAY"),
            (PC_GRAPHICS_LABEL, "GRAPHICS"),
            (PC_ADV_GRAPHICS_LABEL, "ADV. GRAPHICS"),
        ];
        for (hash, expected) in expected_tabs {
            let tab_ptr = text_ptr_for_hash(hash).expect("tab label");
            let tab_str = unsafe { CStr::from_ptr(tab_ptr.cast()) }.to_str().unwrap();
            assert_eq!(tab_str, expected);
        }

        for (t_idx, tab_layout) in guard.tabs.iter().enumerate() {
            for (s_idx, &s_slot) in tab_layout.section_slots.iter().enumerate() {
                let ptr = text_ptr_for_hash(HASH_PREFIX | s_slot).expect("section header");
                let s = unsafe { CStr::from_ptr(ptr.cast()) }.to_str().unwrap();
                assert_eq!(s, TABS[t_idx].sections[s_idx].title);
            }
        }

        for row in &guard.rows {
            let l_ptr = text_ptr_for_hash(HASH_PREFIX | row.label_slot).expect("row label");
            let l_str = unsafe { CStr::from_ptr(l_ptr.cast()) }.to_str().unwrap();
            match row.kind {
                RowKind::Setting(id) => {
                    assert!(l_str.starts_with(id.spec().label), "unexpected label {l_str}");
                }
                RowKind::GraphicsPreset => {
                    assert!(l_str.starts_with("Graphics Preset:"), "unexpected label {l_str}");
                }
            }

            // Generation bit flip resolves to the exact same slot.
            let l_gen = text_ptr_for_hash(HASH_PREFIX | HASH_GEN_BIT | row.label_slot).expect("gen label");
            assert_eq!(l_gen, l_ptr);

            let d_ptr = text_ptr_for_hash(HASH_PREFIX | row.desc_slot).expect("row desc");
            let d_str = unsafe { CStr::from_ptr(d_ptr.cast()) }.to_str().unwrap();
            assert!(!d_str.is_empty());
        }

        assert!(text_ptr_for_hash(0x01c4_6ad2).is_none());
    }

    #[test]
    fn restart_required_badge_marks_start_settings() {
        let entry = RowEntry {
            kind: RowKind::Setting(SettingId::RtQuality),
            is_toggle: false,
            label_slot: 0,
            desc_slot: 0,
            option_count: 4,
        };
        let before = format_row_desc(&entry, 0, false);
        assert!(before.contains("[RESTART REQUIRED]"), "got: {before}");
        let mask = 1u64 << SettingId::RtQuality.index();
        let after = format_row_desc(&entry, mask, false);
        assert!(after.contains("[RESTART REQUIRED - SAVED TO settings.ini]"), "got: {after}");
        assert!(after.contains("Pending restart: RT denoiser tuning"), "got: {after}");
    }

    #[test]
    fn reverting_start_setting_to_boot_value_clears_pending_restart() {
        let mut init = [0u8; 64];
        init[SettingId::Prompts.index()] = 1; // booted on Xbox
        let mut mask = 0u64;
        update_restart_pending(&mut mask, &init, SettingId::Prompts, 2, When::Start);
        assert_ne!(mask & (1u64 << SettingId::Prompts.index()), 0);
        // Reverting back to boot value (1) clears the pending bit.
        update_restart_pending(&mut mask, &init, SettingId::Prompts, 1, When::Start);
        assert_eq!(mask, 0);
    }
}
