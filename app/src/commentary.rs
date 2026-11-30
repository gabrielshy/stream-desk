//! "Commentator page" (Meet setup): a read-only page with the meet's live data for a tablet or
//! laptop on the venue network, served by the overlay server's second listener on port
//! [`PORT`] (`sd_server`, bound to every interface, off unless switched on here).
//!
//! The switch is saved (settings `commentary`, off by default). With it on, the listener starts
//! when the app opens (`persist::apply`, after the overlay server has started) and whenever the
//! switch goes On; Off stops it. Starting and stopping bind and close sockets, so each runs on a
//! short-lived thread, one at a time in the order asked ([`Listener::Real`]); [`poll`] applies the
//! results without blocking. A port already in use is said plainly on the tab and in the
//! activity log, and the switch stays On (switching it Off and On tries again).
//!
//! The address shown for the tablet is this computer's network address, found on the same thread
//! by "connecting" a UDP socket to a documentation address (192.0.2.1, never routed) and reading
//! the local address the system picked: a UDP connect sends nothing. Loopback and 0.0.0.0 are
//! never shown; with no network the tab says to connect one first.
//!
//! Headless runs and tests never bind anything: the listener is [`Listener::None`] until the real
//! window's `on_ready` makes it [`Listener::Real`]; tests and headless scenes use
//! [`Listener::Fake`], which records starts and stops.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};

use crate::state::App;

pub const PORT: u16 = sd_server::COMMENTARY_PORT;
/// How often a running start or stop is looked for.
const WAKE_S: f64 = 0.1;
/// The caption under the block.
pub const CAPTION: &str = "Read-only. Anyone on the same network can open it. Windows may ask to allow it the first time: allow it on private networks.";

/// What starts and stops the listener.
pub enum Listener {
    /// Nothing is ever bound (headless runs, and tests that do not ask for a fake).
    None,
    /// The overlay server's commentary listener (the real window).
    Real,
    /// Tests and headless scenes: counts starts and stops; `port_in_use` makes a start fail as a
    /// taken port does; `addresses` and `clients` are what it reports.
    Fake { starts: u32, stops: u32, port_in_use: bool, addresses: Vec<Ipv4Addr>, clients: usize },
}

/// What the block shows.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Off,
    Starting,
    /// Serving; the addresses a tablet can use (none found: no network).
    On(Vec<Ipv4Addr>),
    /// The start failed: the sentence to show.
    Failed(String),
}

enum Job {
    Start,
    Stop,
}

enum Done {
    Started(Result<Vec<Ipv4Addr>, String>),
    Stopped,
}

pub struct Commentary {
    /// The switch (saved).
    pub on: bool,
    pub listener: Listener,
    pub state: State,
    /// Viewers connected at the last poll.
    pub clients: usize,
    queue: VecDeque<Job>,
    busy: bool,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl Commentary {
    pub fn new() -> Commentary {
        let (tx, rx) = mpsc::channel();
        Commentary { on: false, listener: Listener::None, state: State::Off, clients: 0, queue: VecDeque::new(), busy: false, tx, rx }
    }

    /// A fake listener (tests, headless scenes).
    pub fn fake(addresses: Vec<Ipv4Addr>, clients: usize) -> Listener {
        Listener::Fake { starts: 0, stops: 0, port_in_use: false, addresses, clients }
    }
}

/// This computer's network address, if it has one: the local address a UDP socket "connected"
/// to 192.0.2.1 gets. Sends nothing. Blocking only briefly; run it off the UI thread.
pub fn local_addresses() -> Vec<Ipv4Addr> {
    let probe = || -> Option<Ipv4Addr> {
        let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        s.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
        match s.local_addr().ok()?.ip() {
            IpAddr::V4(a) => Some(a),
            IpAddr::V6(_) => None,
        }
    };
    usable(probe().into_iter().collect())
}

/// Without 0.0.0.0, loopback or duplicates.
pub fn usable(list: Vec<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for a in list.into_iter().filter(|a| !a.is_unspecified() && !a.is_loopback()) {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// "http://192.168.1.20:4780/".
pub fn url(a: Ipv4Addr) -> String {
    format!("http://{a}:{PORT}/")
}

fn start_failed_text(e: &sd_server::Error) -> String {
    match e {
        sd_server::Error::PortInUse(p) => format!("Not served: port {p} is in use by another program."),
        e => format!("Not served: {}.", e.to_string().trim_end_matches('.')),
    }
}

/// Runs the next job if none runs.
fn pump(app: &mut App) {
    let c = &mut app.commentary;
    if c.busy {
        return;
    }
    let Some(job) = c.queue.pop_front() else { return };
    match &mut c.listener {
        Listener::None => {
            let _ = c.tx.send(match job {
                Job::Start => Done::Started(Err("Not served in this window.".into())),
                Job::Stop => Done::Stopped,
            });
        }
        Listener::Fake { starts, stops, port_in_use, addresses, .. } => {
            let _ = c.tx.send(match job {
                Job::Start => {
                    *starts += 1;
                    if *port_in_use { Done::Started(Err(start_failed_text(&sd_server::Error::PortInUse(PORT)))) } else { Done::Started(Ok(usable(addresses.clone()))) }
                }
                Job::Stop => {
                    *stops += 1;
                    Done::Stopped
                }
            });
        }
        Listener::Real => {
            let Some(server) = app.out.server.clone() else {
                let _ = c.tx.send(match job {
                    Job::Start => Done::Started(Err("Not served: the overlay server is not running.".into())),
                    Job::Stop => Done::Stopped,
                });
                return;
            };
            c.busy = true;
            let tx = c.tx.clone();
            let spawned = std::thread::Builder::new().name("sd-commentary-switch".into()).spawn(move || {
                let done = match job {
                    Job::Start => Done::Started(server.start_commentary(PORT).map(|_| local_addresses()).map_err(|e| start_failed_text(&e))),
                    Job::Stop => {
                        server.stop_commentary();
                        Done::Stopped
                    }
                };
                let _ = tx.send(done);
            });
            if spawned.is_err() {
                c.busy = false;
                let _ = c.tx.send(Done::Started(Err("Not served: no background thread.".into())));
            }
        }
    }
}

fn ask(app: &mut App, job: Job) {
    if matches!(job, Job::Start) {
        app.commentary.state = State::Starting;
    }
    app.commentary.queue.push_back(job);
    pump(app);
}

/// The Off | On switch.
pub fn set(app: &mut App, on: bool) {
    if app.commentary.on == on {
        return;
    }
    app.commentary.on = on;
    if on {
        ask(app, Job::Start);
    } else {
        ask(app, Job::Stop);
        app.commentary.state = State::Off;
        app.commentary.clients = 0;
        app.say("Commentator page off.");
    }
}

/// At launch (`persist::apply`): starts the listener when the saved switch is On.
pub fn launch(app: &mut App) {
    if app.commentary.on && matches!(app.commentary.state, State::Off) {
        ask(app, Job::Start);
    }
}

/// From `dispatch::poll`: applies finished starts and stops, runs the next and reads the viewer
/// count. Returns whether anything shown changed, and when to poll again.
pub fn poll(app: &mut App, clock: f64) -> (bool, Option<f64>) {
    let mut changed = false;
    while let Ok(done) = app.commentary.rx.try_recv() {
        app.commentary.busy = false;
        changed = true;
        match done {
            // Switched Off meanwhile: the stop queued after it closes it again.
            Done::Started(_) if !app.commentary.on => {}
            Done::Started(Ok(addresses)) => {
                let line = match addresses.first() {
                    Some(a) => format!("Commentator page on at {}.", url(*a)),
                    None => "Commentator page on. Connect this computer to a network to open it on a tablet.".to_string(),
                };
                app.commentary.state = State::On(addresses);
                app.say(line);
            }
            Done::Started(Err(why)) => {
                // "Commentator page not served: port 4780 is in use by another program."
                let mut chars = why.chars();
                let lower: String = chars.next().map(|c| c.to_lowercase().chain(chars).collect()).unwrap_or_default();
                app.say(format!("Commentator page {lower}"));
                app.commentary.state = State::Failed(why);
            }
            Done::Stopped => {}
        }
        pump(app);
    }
    let clients = match (&app.commentary.listener, &app.commentary.state) {
        (Listener::Real, State::On(_)) => app.out.server.as_ref().map_or(0, |s| s.commentary_clients()),
        (Listener::Fake { clients, .. }, State::On(_)) => *clients,
        _ => 0,
    };
    if clients != app.commentary.clients {
        app.commentary.clients = clients;
        changed = true;
    }
    let wake = (app.commentary.busy || !app.commentary.queue.is_empty()).then_some(clock + WAKE_S);
    (changed, wake)
}
