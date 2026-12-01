use crate::{cpu, log, shell::KernelServices};
use alloc::rc::Rc;
use compiler::{Program, Stop, Task, Trap};
use hal::hlt;

pub const LIMIT: usize = 8;
const GAS: u64 = 1024;
#[derive(Debug, Clone, Copy)]
enum State {
    Ready,
    Yielded,
    Finished,
    Fault(Trap),
}
struct Slot {
    pid: u64,
    name: [u8; 48],
    len: usize,
    task: Option<Task<Rc<Program>>>,
    state: State,
    gas: u64,
    released: usize,
    turns: u64,
}
impl Slot {
    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len]).unwrap()
    }
}
pub struct Table {
    slots: [Option<Slot>; LIMIT],
    cursor: usize,
    next_pid: u64,
    last_tick: u64,
    pub last_fault_bytes: usize,
}
impl Table {
    pub fn new() -> Self {
        Self {
            slots: core::array::from_fn(|_| None),
            cursor: 0,
            next_pid: 1,
            last_tick: cpu::ticks(),
            last_fault_bytes: 0,
        }
    }
    pub fn available(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| s.as_ref().is_none_or(|s| s.task.is_none()))
            .count()
    }
    pub fn start(&mut self, name: &str, program: Rc<Program>) -> u64 {
        let index = self
            .slots
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                self.slots
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let s = s.as_ref()?;
                        s.task.is_none().then_some((s.pid, i))
                    })
                    .min()
                    .unwrap()
                    .1
            });
        let pid = self.next_pid;
        self.next_pid += 1;
        let mut label = [0; 48];
        label[..name.len()].copy_from_slice(name.as_bytes());
        self.slots[index] = Some(Slot {
            pid,
            name: label,
            len: name.len(),
            task: Some(Task::new(program, GAS)),
            state: State::Ready,
            gas: 0,
            released: 0,
            turns: 0,
        });
        pid
    }
    pub fn list(&self) {
        log!("PID STATE GAS VM_BYTES RELEASED TURNS FILE\n");
        for s in self.slots.iter().flatten() {
            let bytes = s.task.as_ref().map_or(0, Task::allocated_bytes);
            match s.state {
                State::Fault(cause) => log!("{} {:?} ", s.pid, cause),
                state => log!("{} {:?} ", s.pid, state),
            }
            log!(
                "{} {} {} {} {}\n",
                s.gas,
                bytes,
                s.released,
                s.turns,
                s.name()
            );
        }
    }
    // One runnable task per timer tick. Rotating past the selected slot prevents starvation.
    pub fn poll(&mut self, foreground: Option<u64>, input_line: Option<&str>) {
        let now = cpu::ticks();
        if self.last_tick == now {
            return;
        }
        self.last_tick = now;
        for _ in 0..LIMIT {
            let i = self.cursor;
            self.cursor = (i + 1) % LIMIT;
            let Some(s) = self.slots[i].as_mut() else {
                continue;
            };
            let Some(task) = s.task.as_mut() else {
                continue;
            };
            let fg = foreground == Some(s.pid);
            let mut host = KernelServices::new(if fg { None } else { Some(s.pid) });
            let stop = task.run_slice(&mut host, if fg { 64 } else { 2 });
            s.turns += 1;
            s.gas = GAS - task.remaining_gas();
            s.state = match stop {
                Ok(Stop::Yielded) => State::Yielded,
                Ok(Stop::SliceExpired) => State::Ready,
                terminal => {
                    s.released = task.released_bytes();
                    s.task = None;
                    match terminal {
                        Ok(_) => {
                            if fg {
                                log!("Finished {}\n", s.name());
                            }
                            State::Finished
                        }
                        Err(f) => {
                            self.last_fault_bytes = s.released;
                            if fg {
                                log!(
                                    "Task fault {}:{}:{} {:?}\n",
                                    s.name(),
                                    f.at.line,
                                    f.at.column,
                                    f.cause
                                );
                            }
                            State::Fault(f.cause)
                        }
                    }
                }
            };
            if host.printed_background {
                if let Some(line) = input_line {
                    log!("compos> {}", line);
                }
            }
            return;
        }
    }
    pub fn wait(&mut self, pid: Option<u64>) {
        while self
            .slots
            .iter()
            .flatten()
            .any(|s| s.task.is_some() && pid.is_none_or(|id| s.pid == id))
        {
            self.poll(pid, None);
            hlt();
        }
    }
}
