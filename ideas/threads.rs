use alloc::boxed::Box;

use crate::memory::VirtualAddress;

// TODO: reconcile with context_switch::{Trapframe, ThreadContext}
// kinda like trapframe, except `gp` should not change?
struct ThreadTrapframe {
    pub ra: usize, // 0
    pub sp: usize, // 8
    // gp intentionally ommitted
    _gp_not_used: usize, // 16
    pub tp: usize,       // 24
    pub t0: usize,       // 32
    pub t1: usize,       // 40
    pub t2: usize,       // 48
    pub s0: usize,       // 56
    pub s1: usize,       // 64
    pub a0: usize,       // 72
    pub a1: usize,       // 80
    pub a2: usize,       // 88
    pub a3: usize,       // 96
    pub a4: usize,       // 104
    pub a5: usize,       // 112
    pub a6: usize,       // 120
    pub a7: usize,       // 128
    pub s2: usize,       // 136
    pub s3: usize,       // 144
    pub s4: usize,       // 152
    pub s5: usize,       // 160
    pub s6: usize,       // 168
    pub s7: usize,       // 176
    pub s8: usize,       // 184
    pub s9: usize,       // 192
    pub s10: usize,      // 200
    pub s11: usize,      // 208
    pub t3: usize,       // 216
    pub t4: usize,       // 224
    pub t5: usize,       // 232
    pub t6: usize,       // 240
    pub pc: usize,       // 248
}

impl ThreadTrapframe {
    fn with_main_and_arg0(
        main_addr: VirtualAddress,
        sp: VirtualAddress,
        arg0: *mut (),
    ) -> ThreadTrapframe {
        ThreadTrapframe {
            ra: 0,
            sp: sp.as_usize(),
            _gp_not_used: 0,
            tp: 0,
            t0: 0,
            t1: 0,
            t2: 0,
            s0: 0,
            s1: 0,
            a0: 0,
            a1: arg0 as usize,
            a2: 0,
            a3: 0,
            a4: 0,
            a5: 0,
            a6: 0,
            a7: 0,
            s2: 0,
            s3: 0,
            s4: 0,
            s5: 0,
            s6: 0,
            s7: 0,
            s8: 0,
            s9: 0,
            s10: 0,
            s11: 0,
            t3: 0,
            t4: 0,
            t5: 0,
            t6: 0,
            pc: main_addr.as_usize(),
        }
    }
}

struct Thread {
    trapframe: ThreadTrapframe,
    f: *mut dyn FnOnce(),
}
impl Drop for Thread {
    fn drop(&mut self) {
        // TODO: only need to free if `start_thread` did not finish (if it did, it would have cleaned up by itself)
        // let f = unsafe { Box::from_raw(self.f) };
    }
}

extern "C" fn start_thread(f: *mut ()) {
    unsafe {
        let f = Box::from_raw(f as *mut Box<dyn FnOnce()>);
        f();
    }
}

fn thread_trapframe_for_spawn(f: *mut dyn FnOnce()) -> ThreadTrapframe {
    let main_addr = VirtualAddress::new(start_thread as usize);
    let sp = VirtualAddress::new(0x9000_0000); // FIXME: actually allocate
    let arg0 = f as *mut ();
    let thread_ctx = ThreadTrapframe::with_main_and_arg0(main_addr, sp, arg0);
    thread_ctx
}

fn spawn<F>(f: F)
where
    F: FnOnce() + 'static,
{
    let f: Box<dyn FnOnce() + 'static> = Box::new(f);
    let f = Box::into_raw(f);

    let th = Thread {
        trapframe: thread_trapframe_for_spawn(f),
        f,
    };
}

fn test() {
    spawn(|| {
        println!("my thread");
        loop {}
    });
}
