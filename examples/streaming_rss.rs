//! Run each mode in a fresh process under /usr/bin/time -v on the same feed.
use gtfs_rapide::{Gtfs, RawGtfs};

fn main() -> Result<(), gtfs_rapide::Error> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("expected raw or stream");
    let path = args.next().expect("expected a ZIP or directory path");
    let gtfs = match mode.as_str() {
        "raw" => Gtfs::try_from(RawGtfs::from_path(path)?)?,
        "stream" => Gtfs::from_path(path)?,
        _ => panic!("expected raw or stream"),
    };
    let times: usize = gtfs.trips.values().map(|t| t.stop_times.len()).sum();
    let points: usize = gtfs.shapes.values().map(Vec::len).sum();
    println!(
        "trips={} stop_times={times} shapes={} points={points} elapsed={:?}",
        gtfs.trips.len(),
        gtfs.shapes.len(),
        gtfs.read_duration
    );
    Ok(())
}
