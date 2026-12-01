use rustc_lexer::{tokenize, TokenKind};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Default)]
struct Metrics {
    loc: usize,
    blocks: usize,
    functions: usize,
}

fn count(source: &str, result: &mut Metrics) {
    let mut line = 0;
    let mut last_code = None;
    let mut pos = 0;
    let mut previous_unsafe = false;
    for token in tokenize(source) {
        let text = &source[pos..pos + token.len];
        pos += token.len;
        let code = !matches!(
            token.kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment { .. }
        );
        if code {
            if previous_unsafe {
                if text == "{" {
                    result.blocks += 1;
                }
                if text == "fn" {
                    result.functions += 1;
                }
            }
            previous_unsafe = text == "unsafe";
        }
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                line += 1;
            }
            if code && !part.trim().is_empty() && last_code != Some(line) {
                result.loc += 1;
                last_code = Some(line);
            }
        }
    }
}
fn scan(path: &Path, metrics: &mut Metrics) {
    println!("cargo:rerun-if-changed={}", path.display());
    for entry in fs::read_dir(path).expect("read source directory") {
        let path = entry.expect("read source entry").path();
        if path.is_dir() {
            scan(&path, metrics);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            println!("cargo:rerun-if-changed={}", path.display());
            count(
                &fs::read_to_string(path).expect("read Rust source"),
                metrics,
            );
        }
    }
}
fn main() {
    let kernel = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let workspace = kernel.parent().unwrap();
    let mut stats = Vec::new();
    for name in ["hal", "common", "compiler", "kernel"] {
        let mut metrics = Metrics::default();
        scan(&workspace.join(name).join("src"), &mut metrics);
        stats.push((name, metrics));
    }
    let hal = &stats[0].1;
    let total = stats.iter().map(|(_, m)| m.loc).sum::<usize>();
    let mut output=format!(
        "pub const TCB_HAL_LOC:usize={};\npub const TCB_SAFE_LOC:usize={};\npub const TCB_UNSAFE_BLOCK_COUNT:usize={};\n",
        hal.loc,total-hal.loc,hal.blocks+hal.functions);
    let basis_points = (hal.loc * 10000 + total / 2) / total;
    output.push_str(&format!(
        "pub const TCB_BASIS_POINTS:usize={basis_points};\n"
    ));
    output.push_str("pub const CRATES:&[(&str,usize,usize,usize)]=&[\n");
    for (name, m) in &stats {
        output.push_str(&format!(
            "({name:?},{},{},{}),\n",
            m.loc, m.blocks, m.functions
        ));
    }
    output.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("tcb.rs"),
        output,
    )
    .unwrap();
}
