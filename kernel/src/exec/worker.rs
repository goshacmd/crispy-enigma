use alloc::boxed::Box;
use core::future::Future;
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use crate::kernel::get_hartid;
use crate::time;

// TODO: proper executor, etc
// TODO: make scheduler only run this thread when at least one task is ready to be run?

struct Task {
    future: core::pin::Pin<Box<dyn Future<Output = ()>>>,
}
impl Task {
    fn new(future: impl Future<Output = ()> + 'static) -> Self {
        Task {
            future: Box::pin(future),
        }
    }

    fn poll(&mut self, context: &mut Context) -> Poll<()> {
        self.future.as_mut().poll(context)
    }
}

// TODO: support multiple tasks
// TODO: wakers, etc
struct Executor {
    task: Task,
}
impl Executor {
    fn run(&mut self) {
        unsafe fn noop_clone(data: *const ()) -> RawWaker {
            unimplemented!();
        }
        unsafe fn noop(data: *const ()) {}
        let noop_vtable = &RawWakerVTable::new(noop_clone, noop, noop, noop);
        let noop_raw_waker = RawWaker::new(core::ptr::null(), noop_vtable);
        let noop_waker = unsafe { Waker::from_raw(noop_raw_waker) };
        let mut ctx = Context::from_waker(&noop_waker);

        loop {
            match self.task.poll(&mut ctx) {
                Poll::Pending => {}
                Poll::Ready(_) => break,
            }
        }

        println!("executor done");
    }
}

pub fn worker() -> ! {
    let hartid = get_hartid();

    println!("worker on hart {}", hartid); // FIXME

    // TODO: async executor should go here

    let t1 = Task::new(task1(hartid));
    let mut executor = Executor { task: t1 };
    executor.run();

    // never return
    loop {}
}

async fn task1(hartid: u8) {
    for i in 0..100 {
        println!("i {} (hart {})", i, hartid);
        sleep(1).await;
    }
}

struct SleepFuture {
    secs: usize,
    ticks_at_start: time::Ticks,
}
impl core::future::Future for SleepFuture {
    type Output = ();
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let ticks_now = time::Time::ticks();
        let seconds = time::secs_between_ticks(ticks_now, self.ticks_at_start);
        if seconds >= self.secs {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
fn sleep(secs: usize) -> SleepFuture {
    SleepFuture {
        secs,
        ticks_at_start: time::Time::ticks(),
    }
}
