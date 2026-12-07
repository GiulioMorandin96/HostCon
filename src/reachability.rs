//! Whether each host answers on its port, for the dot on its card. A check is a TCP connection
//! opened and closed at once: no login, no data sent. Checks run in rounds, on a few threads of
//! their own, never on the interface thread; between rounds nothing runs and nothing is sent.
//! It does not decide when checks are wanted (the setting, the Dashboard in front): `app` does.

use std::collections::{HashMap, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::Id;

/// Time between the end of a round and the start of the next.
pub const INTERVAL: Duration = Duration::from_secs(60);
/// How long a host may take to accept the connection.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// Hosts checked at the same time.
const WORKERS: usize = 8;

/// A host to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: Id,
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Up,
    Down,
}

/// Wakes the interface when a result arrives.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Reachability {
    statuses: HashMap<Id, Reach>,
    /// The round under way; it ends when every worker is done.
    round: Option<Receiver<(Id, Reach)>>,
    /// When the last round ended.
    last: Option<Instant>,
    interval: Duration,
    timeout: Duration,
}

impl Default for Reachability {
    fn default() -> Self {
        Self::new(INTERVAL, TIMEOUT)
    }
}

impl Reachability {
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            statuses: HashMap::new(),
            round: None,
            last: None,
            interval,
            timeout,
        }
    }

    /// `None` until the host has been checked once.
    pub fn status(&self, id: Id) -> Option<Reach> {
        self.statuses.get(&id).copied()
    }

    /// Takes the results that arrived and starts a round when one is due. Returns how long
    /// until it wants to be called again; while a round runs, each result wakes the interface.
    pub fn tick(
        &mut self,
        now: Instant,
        targets: impl FnOnce() -> Vec<Target>,
        wake: Wake,
    ) -> Duration {
        self.collect(now);
        if self.round.is_some() {
            return self.interval;
        }
        let due = self.last.map_or(now, |last| last + self.interval);
        if now < due {
            return due - now;
        }
        let targets = targets();
        // Hosts that left the catalog lose their dot.
        self.statuses
            .retain(|id, _| targets.iter().any(|t| t.id == *id));
        if targets.is_empty() {
            self.last = Some(now);
            return self.interval;
        }
        self.round = Some(start_round(targets, self.timeout, wake));
        self.interval
    }

    /// Stops checking and forgets every result: the dots go away. A round under way finishes
    /// its hosts in progress and sends nothing more.
    pub fn stop(&mut self) {
        self.statuses.clear();
        self.round = None;
        self.last = None;
    }

    fn collect(&mut self, now: Instant) {
        let Some(round) = &self.round else {
            return;
        };
        loop {
            match round.try_recv() {
                Ok((id, reach)) => {
                    self.statuses.insert(id, reach);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.round = None;
                    self.last = Some(now);
                    return;
                }
            }
        }
    }
}

fn start_round(targets: Vec<Target>, timeout: Duration, wake: Wake) -> Receiver<(Id, Reach)> {
    let workers = targets.len().min(WORKERS);
    let queue = Arc::new(Mutex::new(VecDeque::from(targets)));
    let (sender, receiver) = channel();
    for _ in 0..workers {
        let queue = Arc::clone(&queue);
        let sender: Sender<(Id, Reach)> = sender.clone();
        let wake = Arc::clone(&wake);
        let spawned = std::thread::Builder::new()
            .name("reachability".into())
            .spawn(move || {
                loop {
                    // A poisoned queue only means another worker panicked: stop this one too.
                    let Some(target) = queue.lock().ok().and_then(|mut q| q.pop_front()) else {
                        return;
                    };
                    let reach = check(&target.address, target.port, timeout);
                    if sender.send((target.id, reach)).is_err() {
                        // Nobody listens any more (checks turned off).
                        return;
                    }
                    wake();
                }
            });
        // Without threads the round simply has fewer workers, or none: it ends at once and
        // the hosts keep no dot.
        drop(spawned);
    }
    receiver
}

/// Up when some address of the host accepts a TCP connection on `port` within `timeout`.
/// A name that does not resolve is down.
pub fn check(address: &str, port: u16, timeout: Duration) -> Reach {
    let Ok(addresses) = (address, port).to_socket_addrs() else {
        return Reach::Down;
    };
    for socket in addresses {
        if TcpStream::connect_timeout(&socket, timeout).is_ok() {
            return Reach::Up;
        }
    }
    Reach::Down
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A port where nothing listens on this PC.
    fn closed_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn a_listening_port_is_up_and_a_closed_one_down() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = listener.local_addr().unwrap().port();
        assert_eq!(check("127.0.0.1", open, TIMEOUT), Reach::Up);
        assert_eq!(check("127.0.0.1", closed_port(), TIMEOUT), Reach::Down);
        assert_eq!(check("nome.invalid", 22, TIMEOUT), Reach::Down);
    }

    #[test]
    fn a_round_fills_the_statuses_then_waits_for_the_interval() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = listener.local_addr().unwrap().port();
        let targets = vec![
            Target {
                id: 1,
                address: "127.0.0.1".into(),
                port: open,
            },
            Target {
                id: 2,
                address: "127.0.0.1".into(),
                port: closed_port(),
            },
        ];
        let woken = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&woken);
        let wake: Wake = Arc::new(move || *counter.lock().unwrap() += 1);
        let mut checks = Reachability::new(Duration::from_secs(60), TIMEOUT);
        let start = Instant::now();

        checks.tick(start, || targets.clone(), Arc::clone(&wake));
        let waited = Instant::now();
        while checks.round.is_some() && waited.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
            checks.tick(Instant::now(), Vec::new, Arc::clone(&wake));
        }
        assert_eq!(checks.status(1), Some(Reach::Up));
        assert_eq!(checks.status(2), Some(Reach::Down));
        assert_eq!(*woken.lock().unwrap(), 2);

        // Right after a round nothing starts, and no targets are even asked for.
        let next = checks.tick(Instant::now(), || panic!("too early"), Arc::clone(&wake));
        assert!(next > Duration::from_secs(50));

        checks.stop();
        assert_eq!(checks.status(1), None);
    }
}
