include!(concat!(env!("OUT_DIR"), "/tcb.rs"));

pub fn show() {
    crate::log!("TCB audit (first-party Rust src)\ncrate LOC unsafe_blocks unsafe_fns\n");
    for (name, loc, blocks, functions) in CRATES {
        crate::log!("{} {} {} {}\n", name, loc, blocks, functions);
    }
    let total = TCB_HAL_LOC + TCB_SAFE_LOC;
    let percent = TCB_BASIS_POINTS;
    crate::log!(
        "HAL {} LOC | safe {} LOC | total {} LOC\n",
        TCB_HAL_LOC,
        TCB_SAFE_LOC,
        total
    );
    crate::log!(
        "HAL unsafe blocks + unsafe fn: {}\nTCB share: {}.{:02}%\n",
        TCB_UNSAFE_BLOCK_COUNT,
        percent / 100,
        percent % 100
    );
}
