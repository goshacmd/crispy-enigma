use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use core::future::Future;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::{Poll, Waker};
use crossbeam::queue::ArrayQueue;
use futures_util::task::AtomicWaker;
use futures_util::{Stream, StreamExt};

use crate::device::virtio_blk::{
    BlkResponseStatus, FinishedReq, QueueRequestId, VirtIOBlk, SECTOR_SIZE,
};
use crate::share::Global;
use crate::spinlock::Spinlock;

// TODO: writes
// TODO: buffer cache

static VIRTIO_BLK_SINGLETON: Global<Spinlock<VirtIOBlk>> = Global::new(
    "virtio blk already initialized",
    "virtio blk not initialized",
);
pub fn get_virtio_blk() -> &'static Spinlock<VirtIOBlk> {
    VIRTIO_BLK_SINGLETON.get()
}

static RESULT_STORE: Spinlock<BTreeMap<RequestId, Result<SectorData, ()>>> =
    Spinlock::new(BTreeMap::new(), "disk result store");

const INTERRUPT_HANDLER_LOCAL_QUEUE_CAP: usize = 20;
pub fn handle_virtio0_interrupt() {
    let response_queue: ArrayQueue<FinishedReq> =
        ArrayQueue::new(INTERRUPT_HANDLER_LOCAL_QUEUE_CAP);
    get_virtio_blk().lock().handle_interrupt(|finished_req| {
        DISK_RESPONSE_QUEUE
            .get()
            .push(finished_req)
            .map_err(|_| ())
            .expect("could not push virtio result");
    });

    let mut result_store = RESULT_STORE.lock();
    while let Some(finished_req) = response_queue.pop() {
        let id = RequestId(finished_req.req_id.0);
        match finished_req.resp.status {
            BlkResponseStatus::Ok => result_store.insert(id, Ok(finished_req.buf)),
            _ => result_store.insert(id, Err(())),
        };
    }

    DISK_RESPONSE_WAKER.wake();
}

pub fn init_disk(virtio_blk: VirtIOBlk) {
    VIRTIO_BLK_SINGLETON.init(Spinlock::new(virtio_blk, "virtio blk device"));
    init_request_wakers();
}

const DISK_RESPONSE_QUEUE_SIZE: usize = 100;
static DISK_RESPONSE_QUEUE: Global<ArrayQueue<FinishedReq>> = Global::new(
    "disk interrupt response queue already initialized",
    "disk interrupt response queue not initialized",
);
static DISK_RESPONSE_WAKER: AtomicWaker = AtomicWaker::new();
struct DiskResponseStream {
    _private: (),
}
impl DiskResponseStream {
    fn new() -> Self {
        DISK_RESPONSE_QUEUE.init(ArrayQueue::new(DISK_RESPONSE_QUEUE_SIZE));
        DiskResponseStream { _private: () }
    }
}
impl Stream for DiskResponseStream {
    type Item = FinishedReq;

    fn poll_next(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        let queue = DISK_RESPONSE_QUEUE.get();

        if let Some(finished_req) = queue.pop() {
            return Poll::Ready(Some(finished_req));
        }

        DISK_RESPONSE_WAKER.register(cx.waker());
        match queue.pop() {
            Some(finished_req) => {
                DISK_RESPONSE_WAKER.take();
                Poll::Ready(Some(finished_req))
            }
            None => Poll::Pending,
        }
    }
}

pub async fn disk_response_task() {
    let mut responses = DiskResponseStream::new();

    while let Some(finished_req) = responses.next().await {
        let mut result_store = RESULT_STORE.lock();
        let id = RequestId(finished_req.req_id.0);
        match finished_req.resp.status {
            BlkResponseStatus::Ok => result_store.insert(id, Ok(finished_req.buf)),
            _ => result_store.insert(id, Err(())),
        };

        if let Some(waker) = pop_waker_for_request(id) {
            waker.wake();
        }
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RequestId(u64);

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SectorId(pub u64);

fn get_next_request_id() -> RequestId {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    RequestId(NEXT_ID.fetch_add(1, Ordering::SeqCst))
}

#[repr(transparent)]
pub struct ReadResultToken(RequestId);

pub enum ReadResponseErr {
    NotReady(ReadResultToken),
    IOErr,
}

pub type SectorData = Box<[u8; SECTOR_SIZE]>;

// TODO: lock-free request initiation by using atomic request ID generation here instead of the driver + queueing actual driver request instead of performing immediately
fn request_read_block(sector_id: SectorId) -> Result<ReadResultToken, ()> {
    let id = get_next_request_id();

    get_virtio_blk()
        .lock()
        .request_read_block(QueueRequestId(id.0), sector_id.0)?;

    Ok(ReadResultToken(id))
}

fn take_read_response(token: ReadResultToken) -> Result<SectorData, ReadResponseErr> {
    let id = token.0;
    match RESULT_STORE.lock().remove(&id) {
        Some(data_result) => match data_result {
            Ok(data) => Ok(data),
            Err(_) => Err(ReadResponseErr::IOErr),
        },
        None => Err(ReadResponseErr::NotReady(token)),
    }
}

pub fn read_block(
    sector_id: SectorId,
) -> impl Future<Output = Result<SectorData, ReadResponseErr>> {
    ReadBlockFuture {
        sector_id,
        request_token: None,
    }
}

// Keeps request wakers in a ring buffer
// No synchronization is used based on the assumption that buffer size will be enough to prevent concurrent writes to the same slot
// Ideally, a task id mask based waker that wakes all pending requests would be desires to reduce memory footprint (see https://github.com/cbiffle/lilos/blob/main/os/src/exec.rs)
const REQUEST_WAKER_RING_SIZE: usize = 20; // FIXME: larger size is desired but fails allocation on the stack in `init_request_wakers`
static mut REQUEST_WAKERS: MaybeUninit<[AtomicWaker; REQUEST_WAKER_RING_SIZE]> =
    MaybeUninit::uninit();
fn init_request_wakers() {
    unsafe {
        REQUEST_WAKERS.write(core::array::from_fn(|_| AtomicWaker::new()));
    }
}
fn add_waker_for_request(req_id: RequestId, waker: &Waker) {
    unsafe {
        let wakers = REQUEST_WAKERS.assume_init_mut();
        wakers[req_id.0 as usize % REQUEST_WAKER_RING_SIZE].register(waker);
    }
}
fn pop_waker_for_request(req_id: RequestId) -> Option<Waker> {
    unsafe {
        let wakers = REQUEST_WAKERS.assume_init_mut();
        wakers[req_id.0 as usize % REQUEST_WAKER_RING_SIZE].take()
    }
}

struct ReadBlockFuture {
    sector_id: SectorId,
    request_token: Option<ReadResultToken>,
}
impl Future for ReadBlockFuture {
    type Output = Result<SectorData, ReadResponseErr>;

    fn poll(
        mut self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> Poll<Self::Output> {
        if self.request_token.is_none() {
            let req = request_read_block(self.sector_id);
            match req {
                Ok(token) => self.request_token = Some(token),
                Err(_) => return Poll::Ready(Err(ReadResponseErr::IOErr)),
            }
        }

        let mut request_token = self.request_token.take().unwrap();

        match take_read_response(request_token) {
            Ok(data) => return Poll::Ready(Ok(data)),
            Err(ReadResponseErr::IOErr) => return Poll::Ready(Err(ReadResponseErr::IOErr)),
            Err(ReadResponseErr::NotReady(token)) => request_token = token,
        };

        add_waker_for_request(request_token.0, cx.waker());

        match take_read_response(request_token) {
            Ok(data) => Poll::Ready(Ok(data)),
            Err(ReadResponseErr::IOErr) => Poll::Ready(Err(ReadResponseErr::IOErr)),
            Err(ReadResponseErr::NotReady(token)) => {
                self.request_token = Some(token);
                Poll::Pending
            }
        }
    }
}
