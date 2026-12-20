//! Excerpt of the 5 Pause -> Settings detours (`apps/larp/src/hooks.rs` + `crates/larp-game/src/hooks.rs`)
//! verified on Build 1.0.2.1.

// --- crates/larp-game/src/hooks.rs ---
// fill_tabs:     RVA 0x023A_5590, entry &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCE]
// add_category:  RVA 0x023A_5790, entry &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x40]
// fill_rows:     RVA 0x0239_D470, entry &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53]
// screen_update: RVA 0x023A_5BF0, entry &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x80, 0xB9, 0x8C, 0x1B, 0x00, 0x00, 0x01, 0x48, 0x89, 0xCE]
// text_lookup:   RVA 0x0375_D280, entry &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x45, 0x31, 0xC9, 0x31, 0xF6]

// --- apps/larp/src/hooks.rs ---
static NATIVE_FILL_TABS: AtomicUsize = AtomicUsize::new(0);
static NATIVE_ADD_CATEGORY: AtomicUsize = AtomicUsize::new(0);
static NATIVE_FILL_ROWS: AtomicUsize = AtomicUsize::new(0);
static NATIVE_SCREEN_UPDATE: AtomicUsize = AtomicUsize::new(0);
static NATIVE_TEXT_LOOKUP: AtomicUsize = AtomicUsize::new(0);

extern "system" fn native_fill_tabs(screen: usize) -> u64 {
    crate::native_settings::begin_fill_tabs();
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(NATIVE_FILL_TABS.load(Ordering::Acquire)) };
    let result = original(screen);
    if screen != 0 {
        unsafe {
            crate::native_settings::end_fill_tabs(
                screen as *mut u8,
                NATIVE_ADD_CATEGORY.load(Ordering::Acquire),
            );
        }
    }
    result
}

extern "system" fn native_add_category(
    screen: *mut u8,
    cat_ptr: *const u32,
    title_hash: u32,
    desc_hash: u32,
    template: u32,
) -> u64 {
    let original: unsafe extern "win64" fn(*mut u8, *const u32, u32, u32, u32) -> u64 =
        unsafe { std::mem::transmute(NATIVE_ADD_CATEGORY.load(Ordering::Acquire)) };
    let result = unsafe { original(screen, cat_ptr, title_hash, desc_hash, template) };
    if !screen.is_null() {
        unsafe { crate::native_settings::on_category_added(screen, cat_ptr, original) };
    }
    result
}

extern "system" fn native_fill_rows(page_model: usize, category_id: usize) -> u64 {
    let original: extern "system" fn(usize, usize) -> u64 =
        unsafe { std::mem::transmute(NATIVE_FILL_ROWS.load(Ordering::Acquire)) };
    let result = original(page_model, category_id);
    if page_model != 0 && category_id != 0 {
        let category = unsafe { (category_id as *const u32).read() };
        crate::native_settings::observed(category);
        unsafe { crate::native_settings::filled(page_model as *mut u8, category) };
    }
    result
}

extern "system" fn native_screen_update(screen: *mut c_void) {
    let refresh_desc = unsafe { crate::native_settings::before_screen_update(screen) };
    let original: extern "system" fn(*mut c_void) =
        unsafe { std::mem::transmute(NATIVE_SCREEN_UPDATE.load(Ordering::Acquire)) };
    original(screen);
    if refresh_desc {
        unsafe { crate::native_settings::after_screen_update(screen) };
    }
}

extern "system" fn native_text_lookup(ctx: *mut c_void, hash: u32, flag: u32) -> *const u8 {
    if let Some(ptr) = crate::native_settings::text_ptr_for_hash(hash) {
        return ptr;
    }
    let original: extern "system" fn(*mut c_void, u32, u32) -> *const u8 =
        unsafe { std::mem::transmute(NATIVE_TEXT_LOOKUP.load(Ordering::Acquire)) };
    original(ctx, hash, flag)
}
