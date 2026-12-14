//! Side-by-side latency of one fixed batch, excluding runtime construction.

use std::{
    hint::black_box,
    io,
    num::NonZeroUsize,
    thread,
    time::{Duration, Instant},
};

use async_lattice::{
    executor::TaskSpawner,
    native::{Runtime, RuntimeHandle, ThreadPool},
    runtime::{oneshot, timer::Clock},
};

const JOBS: usize = 48;
const ITERATIONS: usize = 400_000;
const WAIT: Duration = Duration::from_millis(4);
const SAMPLES: usize = 11;

#[derive(Clone, Copy)]
enum Work {
    Cpu,
    Timers,
}

fn compute(seed: u64) -> u64 {
    let mut x = black_box(seed);
    for _ in 0..ITERATIONS {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x = x.wrapping_mul(0x2545_f491_4f6c_dd1d);
    }
    black_box(x)
}

fn synchronous(work: Work) -> u64 {
    (1..=JOBS)
        .map(|job| match work {
            Work::Cpu => compute(job as u64),
            Work::Timers => {
                thread::sleep(WAIT);
                job as u64
            }
        })
        .fold(0, u64::wrapping_add)
}

fn asynchronous(
    driver: &mut Runtime,
    work: Work,
    mut assign: impl FnMut() -> RuntimeHandle,
) -> io::Result<u64> {
    let receivers = (1..=JOBS)
        .map(|job| {
            let worker = assign();
            let clock = worker.clone();
            let (send, receive) = oneshot::channel();
            worker.spawn_task(async move {
                let value = match work {
                    Work::Cpu => compute(job as u64),
                    Work::Timers => {
                        clock.sleep_until(Instant::now() + WAIT).await;
                        job as u64
                    }
                };
                let _ = send.send(value);
            });
            receive
        })
        .collect::<Vec<_>>();
    driver.block_on_until(Instant::now() + Duration::from_secs(15), async {
        let mut sum = 0_u64;
        for result in receivers {
            sum = sum.wrapping_add(result.await.map_err(io::Error::other)?);
        }
        Ok(sum)
    })?
}

fn print_stats(label: &str, values: &mut [Duration]) {
    values.sort_unstable();
    let millis = |index: usize| values[index].as_secs_f64() * 1_000.0;
    println!(
        "{label:>12}: median {:8.3} ms  p10 {:8.3}  p90 {:8.3}",
        millis(SAMPLES / 2),
        millis(1),
        millis(SAMPLES - 2)
    );
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let count = args.next().map_or_else(
        || Ok(NonZeroUsize::new(4).unwrap()),
        |arg| arg.parse::<NonZeroUsize>().map_err(io::Error::other),
    )?;
    if let Some(extra) = args.next() {
        return Err(io::Error::other(format!("unexpected argument: {extra}")));
    }
    let owner = ThreadPool::new(count)?;
    let pool = owner.handle();
    let mut local = Runtime::new()?;
    let mut collector = Runtime::new()?;
    let local_handle = local.handle();
    println!(
        "{} {}, CPUs available {}, {} workers, {JOBS} jobs, {SAMPLES} samples",
        std::env::consts::OS,
        std::env::consts::ARCH,
        thread::available_parallelism()?,
        count
    );
    for (name, work) in [
        ("CPU: 400,000 iterations per job", Work::Cpu),
        ("Timers: 4 ms waiting per job", Work::Timers),
    ] {
        let expected = synchronous(work);
        assert_eq!(
            asynchronous(&mut local, work, || local_handle.clone())?,
            expected
        );
        assert_eq!(
            asynchronous(&mut collector, work, || pool.next_worker().unwrap())?,
            expected
        );
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        for sample in 0..SAMPLES {
            for offset in 0..3 {
                let mode = (sample + offset) % 3;
                let start = Instant::now();
                let result = match mode {
                    0 => synchronous(work),
                    1 => asynchronous(&mut local, work, || local_handle.clone())?,
                    _ => asynchronous(&mut collector, work, || pool.next_worker().unwrap())?,
                };
                times[mode].push(start.elapsed());
                assert_eq!(result, expected);
            }
        }
        println!("{name}");
        for (label, values) in ["sync", "async (1)", "parallel"]
            .into_iter()
            .zip(&mut times)
        {
            print_stats(label, values);
        }
    }
    owner.shutdown()
}
