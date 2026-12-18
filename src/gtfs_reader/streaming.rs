use super::{RawGtfsReader, decode};
use crate::serde_helpers::deserialize_optional_time;
use crate::{
    ContinuousPickupDropOff, Error, Gtfs, PickupDropOffType, Shape, StopTime, TicketingType,
    TimepointType,
};
use std::io::Read;

// Mirror RawStopTime's CSV defaults while borrowing both foreign keys from the
// reusable record. Only the headsign needs to outlive that record.
#[derive(Deserialize)]
struct StopRow<'a> {
    trip_id: &'a str,
    stop_id: &'a str,
    #[serde(deserialize_with = "deserialize_optional_time")]
    arrival_time: Option<u32>,
    #[serde(deserialize_with = "deserialize_optional_time")]
    departure_time: Option<u32>,
    stop_sequence: u32,
    stop_headsign: Option<String>,
    #[serde(default)]
    pickup_type: PickupDropOffType,
    #[serde(default)]
    drop_off_type: PickupDropOffType,
    #[serde(default)]
    continuous_pickup: ContinuousPickupDropOff,
    #[serde(default)]
    continuous_drop_off: ContinuousPickupDropOff,
    shape_dist_traveled: Option<f32>,
    #[serde(default)]
    timepoint: TimepointType,
    // Validate this extension even though StopTime doesn't retain it.
    #[serde(default, rename = "ticketing_type")]
    _ticketing_type: Option<TicketingType>,
}

impl RawGtfsReader {
    pub(super) fn enabled_files(&self) -> impl Iterator<Item = &'static str> {
        [
            self.reader.read_stop_times.then_some("stop_times.txt"),
            self.reader.read_shapes.then_some("shapes.txt"),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn stream_file(
        &self,
        gtfs: &mut Gtfs,
        name: &str,
        reader: impl Read,
    ) -> Result<(), Error> {
        if name == "shapes.txt" {
            let mut points = Vec::<Shape>::new();
            let mut flush = |points: &mut Vec<Shape>| {
                if let Some(first) = points.first() {
                    let dest = gtfs.shapes.entry(first.id.clone()).or_default();
                    append_run(dest, points);
                }
            };
            self.for_each_record(reader, name, |record, headers| {
                let point: Shape = decode(record, headers, name)?;
                if points.last().is_some_and(|p| p.id != point.id) {
                    flush(&mut points);
                }
                points.push(point);
                Ok(())
            })?;
            flush(&mut points);
            for points in gtfs.shapes.values_mut() {
                if !points.is_sorted_by_key(|p| p.sequence) {
                    points.sort_by_key(|p| p.sequence);
                }
            }
            return Ok(());
        }

        let mut id = String::new();
        let mut times = Vec::new();
        let mut flush = |id: &str, times: &mut Vec<StopTime>| -> Result<(), Error> {
            if !times.is_empty() {
                let trip = gtfs
                    .trips
                    .get_mut(id)
                    .ok_or_else(|| Error::ReferenceError(id.to_owned()))?;
                append_run(&mut trip.stop_times, times);
            }
            Ok(())
        };
        self.for_each_record(reader, name, |record, headers| {
            let row: StopRow<'_> = decode(record, headers, name)?;
            if row.trip_id != id {
                flush(&id, &mut times)?;
                id.clear();
                id.push_str(row.trip_id);
            }
            let stop = gtfs
                .stops
                .get(row.stop_id)
                .ok_or_else(|| Error::ReferenceError(row.stop_id.to_owned()))?;
            let mut time = StopTime {
                stop: stop.clone(),
                arrival_time: row.arrival_time,
                departure_time: row.departure_time,
                stop_sequence: row.stop_sequence,
                stop_headsign: row.stop_headsign,
                pickup_type: row.pickup_type,
                drop_off_type: row.drop_off_type,
                continuous_pickup: row.continuous_pickup,
                continuous_drop_off: row.continuous_drop_off,
                shape_dist_traveled: row.shape_dist_traveled,
                timepoint: row.timepoint,
            };
            if self.reader.unkown_enum_as_default {
                if matches!(time.pickup_type, PickupDropOffType::Unknown(_)) {
                    time.pickup_type = Default::default();
                }
                if matches!(time.drop_off_type, PickupDropOffType::Unknown(_)) {
                    time.drop_off_type = Default::default();
                }
                if matches!(time.continuous_pickup, ContinuousPickupDropOff::Unknown(_)) {
                    time.continuous_pickup = Default::default();
                }
                if matches!(
                    time.continuous_drop_off,
                    ContinuousPickupDropOff::Unknown(_)
                ) {
                    time.continuous_drop_off = Default::default();
                }
            }
            times.push(time);
            Ok(())
        })?;
        flush(&id, &mut times)?;
        // The same trip may span disjoint runs. Order only after the last run.
        for trip in gtfs.trips.values_mut() {
            let times = &mut trip.stop_times;
            if !times.is_sorted_by(|a, b| a.stop_sequence < b.stop_sequence) {
                // The raw converter pops rows in reverse order before stable sorting.
                times.reverse();
                times.sort_by_key(|t| t.stop_sequence);
            }
        }
        Ok(())
    }
}

// Allocate exactly once for grouped input. For interleaved IDs, allow geometric
// growth on subsequent runs to avoid repeatedly copying the entire destination.
fn append_run<T>(dest: &mut Vec<T>, run: &mut Vec<T>) {
    if dest.is_empty() {
        dest.reserve_exact(run.len());
    }
    dest.append(run);
}

#[cfg(test)]
mod tests {
    use crate::{Gtfs, GtfsReader, RawGtfs};

    #[test]
    fn directory_metadata_read_skips_malformed_shapes() {
        let dir = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir("fixtures/basic").unwrap() {
            let entry = entry.unwrap();
            if entry.path().is_file() {
                std::fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
            }
        }
        std::fs::write(
            dir.path().join("shapes.txt"),
            "shape_id,shape_pt_sequence,shape_pt_lat,shape_pt_lon\nA,1,invalid,2\n",
        )
        .unwrap();

        let reader = || GtfsReader::default().read_stop_times(false);
        assert!(reader().read_from_path(dir.path()).is_err());
        let metadata = || reader().read_shapes(false);
        let raw = metadata().raw().read_from_path(dir.path()).unwrap();
        assert!(raw.shapes.unwrap().unwrap().is_empty());
        let gtfs = metadata().read_from_path(dir.path()).unwrap();
        assert!(gtfs.shapes.is_empty());
        assert!(gtfs.trips["trip1"].stop_times.is_empty());
    }

    #[test]
    fn matches_raw_conversion() {
        for path in [
            "fixtures/basic",
            "fixtures/zips/gtfs_with_bom.zip",
            "fixtures/zips/subdirectory.zip",
            "fixtures/interpolated_stop_times",
        ] {
            for normalize in [true, false] {
                let reader = || GtfsReader::default().unkown_enum_as_default(normalize);
                let raw: RawGtfs = reader().raw().read_from_path(path).unwrap();
                let expected = Gtfs::try_from(raw).unwrap();
                let actual = reader().read_from_path(path).unwrap();
                for (id, trip) in &expected.trips {
                    assert_eq!(
                        serde_json::to_value(&trip.stop_times).unwrap(),
                        serde_json::to_value(&actual.trips[id].stop_times).unwrap()
                    );
                }
                assert_eq!(
                    serde_json::to_value(expected.shapes).unwrap(),
                    serde_json::to_value(actual.shapes).unwrap()
                );
            }
        }
    }

    #[test]
    fn streams_via_rail_stop_with_empty_ticketing_type() {
        let mut gtfs = GtfsReader::default()
            .read_stop_times(false)
            .read_from_path("fixtures/basic")
            .unwrap();
        gtfs.trips.insert("499".into(), gtfs.trips["trip1"].clone());
        gtfs.stops.insert("119".into(), gtfs.stops["stop2"].clone());

        let times = "trip_id,arrival_time,departure_time,stop_id,stop_sequence,stop_headsign,\
                     pickup_type,drop_off_type,shape_dist_traveled,timepoint,ticketing_type\n\
                     499,17:40:00,17:40:00,119,1,,,,,1,";
        GtfsReader::default()
            .raw()
            .stream_file(&mut gtfs, "stop_times.txt", times.as_bytes())
            .unwrap();

        let stops = &gtfs.trips["499"].stop_times;
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].stop_sequence, 1);
        assert_eq!(stops[0].arrival_time, Some(63_600));
    }

    #[test]
    fn merges_disjoint_runs_and_flushes_last_record() {
        let mut gtfs = GtfsReader::default()
            .read_stop_times(false)
            .read_shapes(false)
            .read_from_path("fixtures/basic")
            .unwrap();
        assert!(gtfs.shapes.is_empty());
        assert!(gtfs.trips["trip1"].stop_times.is_empty());
        gtfs.trips
            .insert("other".into(), gtfs.trips["trip1"].clone());
        let reader = GtfsReader::default().raw();
        let times = "trip_id,stop_id,arrival_time,departure_time,stop_sequence\n\
                     trip1,stop2,,,9\nother,stop3,,,1\ntrip1,stop4,,,2";
        reader
            .stream_file(&mut gtfs, "stop_times.txt", times.as_bytes())
            .unwrap();
        assert_eq!(gtfs.trips["trip1"].stop_times.len(), 2);
        assert_eq!(gtfs.trips["trip1"].stop_times[0].stop_sequence, 2);
        assert_eq!(gtfs.trips["other"].stop_times.len(), 1);
        let shapes = "shape_id,shape_pt_sequence,shape_pt_lat,shape_pt_lon\n\
                      A,9,1,2\nB,3,1,2\nA,1,1,2";
        reader
            .stream_file(&mut gtfs, "shapes.txt", shapes.as_bytes())
            .unwrap();
        assert_eq!(gtfs.shapes["A"].len(), 2);
        assert_eq!(gtfs.shapes["A"][0].sequence, 1);
        assert_eq!(gtfs.shapes["B"].len(), 1);
    }
}
