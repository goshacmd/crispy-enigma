use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::task::Wake;
use core::future::Future;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::{Context, Poll, Waker};
use crossbeam::queue::ArrayQueue;

use crate::arch::get_hartid;
use crate::console::console_echo_task;
use crate::disk::disk_response_task;
use crate::time::{sleep, Duration, Instant};

use rrosfs::FsApi;

// TODO: proper executor, etc
// TODO: make scheduler only run this thread when at least one task is ready to be run?

pub fn get_current_worker_task_id() -> Option<WorkerTaskId> {
    // TODO:
    todo!("make it work, need to be able if worker thread is currently running");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkerTaskId(usize);
fn get_next_worker_task_id() -> WorkerTaskId {
    static NEXT_TID: AtomicUsize = AtomicUsize::new(1);

    let next = NEXT_TID.fetch_add(1, Ordering::SeqCst);
    WorkerTaskId(next)
}

struct WorkerTask {
    id: WorkerTaskId,
    future: core::pin::Pin<Box<dyn Future<Output = ()>>>,
}
impl WorkerTask {
    fn new(future: impl Future<Output = ()> + 'static) -> Self {
        WorkerTask {
            id: get_next_worker_task_id(),
            future: Box::pin(future),
        }
    }

    fn poll(&mut self, context: &mut Context) -> Poll<()> {
        self.future.as_mut().poll(context)
    }
}

// TODO: prevent double `wake` call from adding the task to the queue twice
struct WorkerTaskWaker {
    task_id: WorkerTaskId,
    task_queue: Arc<ArrayQueue<WorkerTaskId>>,
}
impl WorkerTaskWaker {
    fn new(task_id: WorkerTaskId, task_queue: Arc<ArrayQueue<WorkerTaskId>>) -> Waker {
        Waker::from(Arc::new(WorkerTaskWaker {
            task_id,
            task_queue,
        }))
    }

    fn wake_task(&self) {
        self.task_queue
            .push(self.task_id)
            .expect("task queue is full, cannot wake");
    }
}
impl Wake for WorkerTaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_task()
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_task()
    }
}

// TODO: support multiple tasks
// TODO: wakers, etc
const EXECUTOR_QUEUE_CAPCITY: usize = 100;
struct Executor {
    tasks: BTreeMap<WorkerTaskId, WorkerTask>,
    task_queue: Arc<ArrayQueue<WorkerTaskId>>,
    waker_cache: BTreeMap<WorkerTaskId, Waker>,
}
impl Executor {
    fn new() -> Self {
        Executor {
            tasks: BTreeMap::new(),
            task_queue: Arc::new(ArrayQueue::new(EXECUTOR_QUEUE_CAPCITY)),
            waker_cache: BTreeMap::new(),
        }
    }

    fn spawn(&mut self, task: WorkerTask) {
        let task_id = task.id;
        if self.tasks.insert(task_id, task).is_some() {
            panic!("task with same ID already exists");
        }
        self.task_queue.push(task_id).expect("task queue is full");
    }

    fn run_ready_tasks(&mut self) {
        let Self {
            tasks,
            task_queue,
            waker_cache,
        } = self;

        while let Some(task_id) = task_queue.pop() {
            let task = match tasks.get_mut(&task_id) {
                Some(task) => task,
                None => continue, // does not exist anymore, ignore
            };
            let waker = waker_cache
                .entry(task_id)
                .or_insert_with(|| WorkerTaskWaker::new(task_id, task_queue.clone()));
            let mut context = Context::from_waker(waker);
            match task.poll(&mut context) {
                Poll::Ready(()) => {
                    tasks.remove(&task_id);
                    waker_cache.remove(&task_id);
                }
                Poll::Pending => {}
            }
        }
    }

    fn run(&mut self) {
        loop {
            self.run_ready_tasks();
        }
    }
}

pub fn worker_thread() -> ! {
    println!("worker on hart {}", get_hartid()); // FIXME

    let mut executor = Executor::new();
    executor.spawn(WorkerTask::new(console_echo_task()));
    executor.spawn(WorkerTask::new(disk_response_task()));
    executor.spawn(WorkerTask::new(task1()));
    executor.spawn(WorkerTask::new(task2()));
    executor.run();

    // never return
    loop {}
}

async fn task1() {
    for i in 0..100 {
        println!("i {} * 10 sec", i);
        sleep(Duration::from_secs(10)).await;
    }
}

async fn task2() {
    use crate::disk;

    // FIXME:

    println!("test read");

    let result = disk::read_block(disk::SectorId(1)).await;
    match result {
        Ok(data) => println!("read! first byte = {:#x}", data[0]),
        Err(_) => println!("read error"),
    }
    println!("task 2 read test done, initing fs");

    let mut disk = crate::disk::fs::OsDisk::get();
    let mut fs = crate::disk::fs::get_fs(&mut disk).await.unwrap();
    println!("task 2 - fs init done");

    let path = rrosfs::Path::parse("/").unwrap();
    let st = fs.stat(&path).await;
    println!("task 2 - fs root stat {:?}", st);
}
