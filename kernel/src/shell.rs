use crate::{bench, console, cpu, log, memory, tasks::Table};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use common::CapSet;
use compiler::{Diagnostic, Program, Services};
use hal::hlt;

const MAX_FILES: usize = 16;
const MAX_LINE: usize = 1024;
const DEFAULT_CAPS: CapSet = CapSet::PRINT.union(CapSet::TIMER);
const DEMOS: &[(&str, &str)] = &[
    (
        "native_sum.vlang",
        include_str!("../demos/native_sum.vlang"),
    ),
    (
        "bounds_bench.vlang",
        include_str!("../demos/bounds_bench.vlang"),
    ),
    (
        "bounds_trap.vlang",
        include_str!("../demos/bounds_trap.vlang"),
    ),
    ("fib.vlang", include_str!("../demos/fib.vlang")),
    ("cap_vga.vlang", include_str!("../demos/cap_vga.vlang")),
    ("bad_type.vlang", include_str!("../demos/bad_type.vlang")),
    ("infinite.vlang", include_str!("../demos/infinite.vlang")),
    ("divzero.vlang", include_str!("../demos/divzero.vlang")),
    ("vga_demo.vlang", include_str!("../demos/vga_demo.vlang")),
];

struct File {
    source: String,
    compiled: Option<(CapSet, Rc<Program>)>,
}
impl File {
    fn new(source: &str) -> Self {
        Self {
            source: source.into(),
            compiled: None,
        }
    }
    fn program(&mut self, caps: CapSet) -> Result<Rc<Program>, Diagnostic> {
        if let Some((cached, program)) = &self.compiled {
            if *cached == caps {
                return Ok(Rc::clone(program));
            }
        }
        let program = Rc::new(compiler::compile_with_caps(&self.source, caps)?);
        self.compiled = Some((caps, Rc::clone(&program)));
        Ok(program)
    }
}

pub(crate) struct KernelServices {
    background: Option<u64>,
    pub printed_background: bool,
}
impl KernelServices {
    pub fn new(background: Option<u64>) -> Self {
        Self {
            background,
            printed_background: false,
        }
    }
    fn prefix(&mut self) {
        if let Some(pid) = self.background {
            if !self.printed_background {
                log!("\n");
                self.printed_background = true;
            }
            log!("[{}] ", pid);
        }
    }
}
impl Services for KernelServices {
    fn print(&mut self, n: i64) {
        self.prefix();
        log!("{}\n", n);
    }
    fn print_bool(&mut self, b: bool) {
        self.prefix();
        log!("{}\n", b);
    }
    fn ticks(&mut self) -> i64 {
        cpu::ticks() as i64
    }
    fn draw(&mut self, cell: common::VgaCell) {
        console::draw(cell);
    }
}
fn diagnostic(name: &str, d: Diagnostic) {
    log!("{}:{}:{}: {}\n", name, d.at.line, d.at.column, d.message);
}
fn inspect(name: &str, source: &str, caps: CapSet, opt: bool) -> Result<(), Diagnostic> {
    log!("Tokens\n");
    for token in compiler::syntax::lex(source)? {
        if !token.text.is_empty() {
            log!("{}:{} {}  ", token.at.line, token.at.column, token.text);
        }
    }
    log!("\nAST\n");
    let ast = compiler::syntax::parse(source)?;
    for f in &ast {
        log!("{:?}\n", f);
    }
    log!("Verifier\n");
    let program = compiler::verify_with_options(&ast, caps, opt)?;
    let r = &program.bounds;
    log!(
        "Bounds: {} accesses, {} eliminated, {} retained\n",
        r.total_accesses,
        r.checks_eliminated,
        r.checks_retained
    );
    for a in &r.details {
        log!(
            "{}:{} {} len={} interval=[{},{}] {}\n",
            a.span.line,
            a.span.column,
            if a.store { "store" } else { "load" },
            a.length,
            a.interval.min,
            a.interval.max,
            if a.eliminated {
                "eliminated"
            } else {
                "retained"
            }
        );
    }
    log!("Verified {}\nBytecode\n", name);
    for f in &ast {
        log!("fn {}\n", f.name);
        for (pc, (at, op)) in program.instructions(&f.name).unwrap().iter().enumerate() {
            log!("{:03} {:?}  ({}:{})\n", pc, op, at.line, at.column);
        }
    }
    Ok(())
}
fn split(text: &str) -> (&str, &str) {
    text.trim()
        .split_once(char::is_whitespace)
        .map_or((text.trim(), ""), |(a, b)| (a, b.trim_start()))
}
fn command(files: &mut BTreeMap<String, File>, tasks: &mut Table, line: &str) {
    let (cmd, args) = split(line);
    let mut args = args;
    let mut opt = true;
    let mut native = false;
    let mut grant = None;
    if matches!(cmd, "compile" | "run" | "spawn" | "inspect") {
        loop {
            let (flag, rest) = split(args);
            if flag == "--jit" && cmd == "run" {
                native = true;
            } else if flag == "--no-opt" && cmd == "inspect" {
                opt = false;
            } else if let Some(list) = flag.strip_prefix("--cap=") {
                if grant.is_some() {
                    log!("Specify --cap only once\n");
                    return;
                }
                match CapSet::from_str_list(list) {
                    Ok(caps) => grant = Some(caps),
                    Err(message) => {
                        log!("Invalid --cap: {}\n", message);
                        return;
                    }
                }
            } else {
                break;
            }
            args = rest;
        }
    }
    let caps = grant.unwrap_or(DEFAULT_CAPS);
    match cmd {
        "tcb" => crate::tcb::show(),
        ""=>{}
        "help" => log!("ls | cat FILE | mem | clear | help\nwrite FILE CODE | inspect FILE [also: inspect --no-opt FILE] | compile FILE | run FILE\nrun --jit FILE | wxtest write | wxtest exec\nspawn FILE... | ps | tcb | wait | bench [samples] | bench --csv | demo [--auto]\ncompile/run/inspect/spawn: optional --cap=LIST before filename\nCaps: print,timer,vga,sched or none or all (default print,timer)\n"),
        "ls" => {for name in files.keys(){log!("{}\n",name);}}
        "clear" => console::clear(),
        "ps" => tasks.list(),
        "wxtest" => if let Err(e)=crate::jit::test(args){log!("{}\n",e);},
        "wait" => tasks.wait(None),
        "bench" => {
            let n=if args.is_empty() || args=="--csv"{Some(501)}else{args.parse::<usize>().ok()};
            match n {Some(n @ 1..=10001)=>bench::run(n,args=="--csv"),_=>log!("Usage: bench [1..10001]\n")}
        }
        "spawn" => {
            let names=args.split_whitespace();
            let count=names.clone().count();
            if count==0 || count>tasks.available(){log!("Supply files within the available task slots\n");return;}
            let mut batch=Vec::with_capacity(count);
            for name in names{
                let Some(file)=files.get_mut(name) else {log!("Missing file: {}\n",name);return};
                match file.program(caps){
                    Ok(p)=>batch.push((name,p)),
                    Err(d)=>{diagnostic(name,d);return;}
                }
            }
            for (name,program) in batch{log!("Started {} {}\n",tasks.start(name,program),name);}
        }
        "mem" => {let (used,total)=memory::usage();log!("Heap {} used / {} bytes\nLast fault released {} VM bytes\nJIT frames in use: {} / 512\n",used,total,tasks.last_fault_bytes,crate::jit::active());}
        "write" => {
            let (name,source)=split(args);
            if source.is_empty() || name.len()>48 || !name.bytes().all(|b|b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
                log!("Usage: write FILE CODE (filename up to 48 characters)\n");return;
            }
            if !files.contains_key(name) && files.len()>=MAX_FILES { log!("RAMFS full\n");return; }
            files.insert(name.into(),File::new(source));log!("Wrote {}\n",name);
        }
        "cat"|"inspect"|"compile"|"run" => {
            let Some(file)=files.get_mut(args) else {log!("Missing file: {}\n",args);return};
            if cmd=="cat"{log!("{}\n",file.source);return;}
            if cmd=="inspect"{if let Err(d)=inspect(args,&file.source,caps,opt){diagnostic(args,d);}return;}
            match file.program(caps){
                Err(d)=>diagnostic(args,d),
                Ok(program) if native=>{if let Err(e)=crate::jit::run(args,&program){log!("{}\n",e);}},
                Ok(program) if cmd=="run"=>{
                    if tasks.available()==0{log!("Task table full\n");return;}
                    let id=tasks.start(args,program);tasks.wait(Some(id));
                },
                Ok(_)=>log!("Compiled {}\n",args),
            }
        }
        _=>log!("Unknown command. Type help.\n"),
    }
}

const STAGES: [&str; 6] = [
    "Hardware protection and trusted code",
    "Compile-time capabilities",
    "Array bounds analysis",
    "Task fault reclamation",
    "Sealed native execution",
    "Cycle measurements",
];
fn stage(i: usize, files: &mut BTreeMap<String, File>, tasks: &mut Table) {
    log!("Stage {} of 6 - {}\n", i + 1, STAGES[i]);
    let mut run = |cmd: &str| {
        log!("> {}\n", cmd);
        command(files, tasks, cmd);
    };
    match i {
        0 => {
            let (nx, wp) = hal::jit::protection_flags();
            log!("EFER.NXE={} CR0.WP={}\n", nx as u8, wp as u8);
            run("tcb");
        }
        1 => {
            run("run cap_vga.vlang");
            run("run --cap=print,vga cap_vga.vlang");
        }
        2 => run("inspect bounds_bench.vlang"),
        3 => {
            run("wait");
            run("compile divzero.vlang");
            run("compile bounds_trap.vlang");
            run("mem");
            let before = memory::usage().0;
            run("run divzero.vlang");
            run("run bounds_trap.vlang");
            let after = memory::usage().0;
            run("mem");
            log!(
                "Heap change after both tasks: {} bytes\n",
                after as i64 - before as i64
            );
        }
        4 => {
            run("run --jit native_sum.vlang");
            log!("Hardware probes available: wxtest write | wxtest exec\n");
        }
        5 => run("bench"),
        _ => unreachable!(),
    }
}
pub fn start() -> ! {
    let mut files = DEMOS
        .iter()
        .map(|&(n, s)| (String::from(n), File::new(s)))
        .collect();
    let mut line = String::with_capacity(MAX_LINE);
    let mut tasks = Table::new();
    let mut demo_stage = None;
    let mut overflow = false;
    let mut previous_cr = false;
    log!("Type help for commands.\ncompos> ");
    loop {
        tasks.poll(None, Some(&line));
        let Some(byte) = cpu::read_key().or_else(console::read_serial) else {
            hlt();
            continue;
        };
        if byte == b'\n' && previous_cr {
            previous_cr = false;
            continue;
        }
        previous_cr = byte == b'\r';
        match byte {
            b'\r' | b'\n' => {
                log!("\n");
                if overflow {
                    log!("Command exceeds {} bytes\n", MAX_LINE);
                } else if let Some(next) = demo_stage {
                    if line.is_empty() {
                        stage(next, &mut files, &mut tasks);
                        demo_stage = (next + 1 < STAGES.len()).then_some(next + 1);
                    }
                } else if line.trim() == "demo" {
                    stage(0, &mut files, &mut tasks);
                    demo_stage = Some(1);
                } else if line.trim() == "demo --auto" {
                    for next in 0..STAGES.len() {
                        stage(next, &mut files, &mut tasks);
                    }
                } else {
                    command(&mut files, &mut tasks, &line);
                }
                line.clear();
                overflow = false;
                if demo_stage.is_some() {
                    log!("Press Enter to continue > ");
                } else {
                    log!("compos> ");
                }
            }
            8 | 127 if !overflow => {
                if line.pop().is_some() {
                    log!("\x08");
                }
            }
            32..=126 if !overflow => {
                if line.len() == MAX_LINE {
                    overflow = true;
                } else {
                    line.push(byte as char);
                    log!("{}", byte as char);
                }
            }
            _ => {}
        }
    }
}
