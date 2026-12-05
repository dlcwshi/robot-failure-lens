// SPDX-License-Identifier: MPL-2.0
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use mp4parse::{SampleEntry, TimeOffsetVersion, Track, TrackType};

pub struct Timeline {
    pub samples: u64,
    pub timescale: u64,
    pub ticks_per_sample: u64,
}

impl Timeline {
    pub fn seconds_at(&self, sample: u64) -> f64 {
        // The caller has bounded sample by the duration checked in read().
        (sample * self.ticks_per_sample) as f64 / self.timescale as f64
    }
}

pub fn read(path: &Path, fps: f64) -> Result<Timeline> {
    let mut reader = BufReader::new(File::open(path)?);
    let size = reader.get_ref().metadata()?.len();
    let mut payloads = Vec::new();
    let mut movie_duration = None;
    boxes(&mut reader, 0, size, |reader, tag, start, end| {
        match &tag {
            b"moov" => {
                ensure!(movie_duration.is_none(), "multiple MP4 moov boxes");
                movie_duration = Some(check_movie(reader, start, end)?);
            }
            b"mdat" => payloads.push(start..end),
            b"moof" => anyhow::bail!("fragmented MP4 is unsupported"),
            _ => {}
        }
        Ok(())
    })?;
    let movie_duration = movie_duration.context("MP4 missing moov")?;
    ensure!(!payloads.is_empty(), "MP4 missing mdat");

    reader.seek(SeekFrom::Start(0))?;
    let mp4 = mp4parse::read_mp4(&mut reader).context("parse MP4")?;
    ensure!(mp4.mvex.is_none(), "fragmented MP4 is unsupported");
    let mut videos = mp4
        .tracks
        .iter()
        .filter(|track| track.track_type == TrackType::Video);
    let track = videos.next().context("MP4 has no video track")?;
    ensure!(videos.next().is_none(), "MP4 has multiple video tracks");

    let timescale = track.timescale.context("MP4 missing video timescale")?.0;
    ensure!(timescale > 0, "MP4 video timescale is zero");
    let duration = track.duration.context("MP4 missing video duration")?.0;
    let stts = &track.stts.as_ref().context("MP4 missing stts")?.samples;
    let delta = u64::from(stts.first().context("MP4 empty stts")?.sample_delta);
    ensure!(
        delta > 0
            && stts
                .iter()
                .all(|entry| entry.sample_count > 0 && u64::from(entry.sample_delta) == delta),
        "MP4 video is not constant rate"
    );
    let count: u64 = stts.iter().map(|entry| u64::from(entry.sample_count)).sum();
    ensure!(
        count <= u64::from(u32::MAX) && count.checked_mul(delta) == Some(duration),
        "MP4 stts and mdhd durations disagree"
    );
    let frames_from_duration = duration as f64 * fps / timescale as f64;
    let tolerance = (frames_from_duration * 8.0 * f64::EPSILON).max(1e-9);
    ensure!(
        (frames_from_duration - count as f64).abs() <= tolerance,
        "MP4 sample rate {timescale}/{delta} differs from dataset fps {fps}"
    );

    if let Some(ctts) = &track.ctts {
        ensure!(
            ctts.samples.iter().all(|entry| entry.sample_count != 0
                && matches!(
                    entry.time_offset,
                    TimeOffsetVersion::Version0(0) | TimeOffsetVersion::Version1(0)
                ))
                && ctts
                    .samples
                    .iter()
                    .map(|entry| u64::from(entry.sample_count))
                    .sum::<u64>()
                    == count,
            "MP4 nonzero or incomplete composition offsets are unsupported"
        );
    }

    let movie_scale = mp4.timescale.context("MP4 missing movie timescale")?.0;
    let header = track
        .tkhd
        .as_ref()
        .context("MP4 missing video track header")?;
    ensure!(
        movie_scale > 0 && !header.disabled,
        "MP4 video track is disabled or has no movie timescale"
    );
    // Compare durations in a common scale using integers. An edit ending at
    // the last sample's PTS would exclude that sample from the movie.
    let sample_end = u128::from(duration) * u128::from(movie_scale);
    let sample_period = u128::from(delta) * u128::from(movie_scale);
    for (field, ticks) in [
        ("elst", track.edited_duration.map(|time| time.0)),
        ("tkhd", Some(header.duration)),
        ("mvhd", Some(movie_duration)),
    ] {
        let Some(ticks) = ticks else { continue };
        let presentation_end = u128::from(ticks) * u128::from(timescale);
        ensure!(
            presentation_end >= sample_end,
            "MP4 {field} ends before the final video sample ends ({ticks}/{movie_scale} s vs {duration}/{timescale} s)"
        );
        // The movie may be longer than this track, for example due to audio.
        // For the video track and its edit, allow only rounding up with an
        // excess smaller than both one movie tick and one video sample.
        ensure!(
            field == "mvhd"
                || presentation_end - sample_end < u128::from(timescale).min(sample_period),
            "MP4 {field} extends beyond a rounding tick or a video sample ({ticks}/{movie_scale} s vs {duration}/{timescale} s)"
        );
    }

    check_sample_bytes(track, count, &payloads)?;
    Ok(Timeline {
        samples: count,
        timescale,
        ticks_per_sample: delta,
    })
}

// mp4parse does not expose movie duration or every edit field.
fn check_movie(reader: &mut (impl Read + Seek), start: u64, end: u64) -> Result<u64> {
    let mut duration = None;
    boxes(reader, start, end, |reader, tag, start, end| {
        match &tag {
            b"mvhd" => {
                ensure!(duration.is_none(), "multiple MP4 mvhd boxes");
                duration = Some(read_movie_duration(reader, end - start)?);
            }
            b"trak" => check_edits(reader, start, end)?,
            _ => {}
        }
        Ok(())
    })?;
    duration.context("MP4 missing mvhd")
}

fn read_movie_duration(reader: &mut impl Read, size: u64) -> Result<u64> {
    ensure!(size >= 4, "truncated MP4 mvhd");
    let mut full_box = [0; 4];
    reader.read_exact(&mut full_box)?;
    let duration = match full_box[0] {
        0 => {
            ensure!(size >= 20, "truncated MP4 mvhd version 0");
            let mut fields = [0; 16];
            reader.read_exact(&mut fields)?;
            let value = u32::from_be_bytes(fields[12..].try_into()?);
            ensure!(value != u32::MAX, "MP4 mvhd duration is unknown");
            u64::from(value)
        }
        1 => {
            ensure!(size >= 32, "truncated MP4 mvhd version 1");
            let mut fields = [0; 28];
            reader.read_exact(&mut fields)?;
            let value = u64::from_be_bytes(fields[20..].try_into()?);
            ensure!(value != u64::MAX, "MP4 mvhd duration is unknown");
            value
        }
        _ => anyhow::bail!("unsupported MP4 mvhd version"),
    };
    Ok(duration)
}

// Allow only edits that preserve the media start and playback rate.
fn check_edits(reader: &mut (impl Read + Seek), start: u64, end: u64) -> Result<()> {
    let mut edits = 0;
    boxes(reader, start, end, |reader, tag, start, end| {
        if &tag != b"edts" {
            return Ok(());
        }
        boxes(reader, start, end, |reader, tag, start, end| {
            ensure!(&tag == b"elst", "unsupported MP4 edit box");
            edits += 1;
            ensure!(
                edits == 1 && matches!(end - start, 20 | 28),
                "unsupported MP4 edit list"
            );
            let length = usize::try_from(end - start)?;
            let mut bytes = [0; 28];
            reader.read_exact(&mut bytes[..length])?;
            let version = bytes[0];
            ensure!(
                bytes[1..8] == [0, 0, 0, 0, 0, 0, 1],
                "MP4 edit list must contain one non-looping entry"
            );
            let media_time = match (version, length) {
                (0, 20) => &bytes[12..16],
                (1, 28) => &bytes[16..24],
                _ => anyhow::bail!("unsupported MP4 edit list version"),
            };
            ensure!(
                media_time.iter().all(|byte| *byte == 0)
                    && bytes[length - 4..length] == [0, 1, 0, 0],
                "MP4 edit changes start time or playback rate"
            );
            Ok(())
        })
    })
}

fn boxes<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    mut inspect: impl FnMut(&mut R, [u8; 4], u64, u64) -> Result<()>,
) -> Result<()> {
    let mut cursor = start;
    while cursor < end {
        ensure!(
            end - cursor >= 8,
            "truncated MP4 box header at byte {cursor}"
        );
        reader.seek(SeekFrom::Start(cursor))?;
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let short_size = u32::from_be_bytes(header[..4].try_into()?);
        let tag = header[4..].try_into()?;
        let (length, header_size) = match short_size {
            0 => (end - cursor, 8),
            1 => {
                ensure!(end - cursor >= 16, "truncated MP4 extended box header");
                reader.read_exact(&mut header)?;
                (u64::from_be_bytes(header), 16)
            }
            n => (u64::from(n), 8),
        };
        ensure!(
            length >= header_size && length <= end - cursor,
            "invalid MP4 box size at byte {cursor}"
        );
        inspect(reader, tag, cursor + header_size, cursor + length)?;
        cursor += length;
    }
    Ok(())
}

fn check_sample_bytes(track: &Track, count: u64, payloads: &[std::ops::Range<u64>]) -> Result<()> {
    let sizes = track.stsz.as_ref().context("MP4 missing stsz")?;
    ensure!(
        sizes.sample_size == 0 && sizes.sample_sizes.len() as u64 == count,
        "unsupported fixed sample sizes or inconsistent MP4 stsz count"
    );
    let chunks = &track
        .stco
        .as_ref()
        .context("MP4 missing stco/co64")?
        .offsets;
    let runs = &track.stsc.as_ref().context("MP4 missing stsc")?.samples;
    let descriptions = &track
        .stsd
        .as_ref()
        .context("MP4 missing stsd")?
        .descriptions;
    ensure!(
        matches!(descriptions.as_slice(), [SampleEntry::Video(description)] if description.protection_info.is_empty()),
        "MP4 requires one recognized unencrypted video sample description"
    );
    ensure!(
        !chunks.is_empty()
            && runs.first().is_some_and(|run| run.first_chunk == 1)
            && runs
                .iter()
                .all(|run| u64::from(run.first_chunk) <= chunks.len() as u64
                    && run.samples_per_chunk > 0
                    && run.sample_description_index == 1)
            && runs
                .windows(2)
                .all(|pair| pair[0].first_chunk < pair[1].first_chunk),
        "invalid MP4 sample-to-chunk mapping"
    );

    let mut run = 0;
    let mut next_sample = 0;
    let mut previous_end = 0;
    let mut payload = 0;
    for (i, &offset) in chunks.iter().enumerate() {
        if runs
            .get(run + 1)
            .is_some_and(|entry| u64::from(entry.first_chunk) == i as u64 + 1)
        {
            run += 1;
        }
        let end_sample = next_sample + u64::from(runs[run].samples_per_chunk);
        ensure!(
            end_sample <= count,
            "MP4 chunk {} exceeds sample count",
            i + 1
        );
        let mut byte_end = offset;
        for &size in
            &sizes.sample_sizes[usize::try_from(next_sample)?..usize::try_from(end_sample)?]
        {
            ensure!(size > 0, "empty video sample in MP4 chunk {}", i + 1);
            byte_end = byte_end
                .checked_add(u64::from(size))
                .context("MP4 sample offset overflow")?;
        }
        while payload < payloads.len() && payloads[payload].end <= offset {
            payload += 1;
        }
        ensure!(
            offset >= previous_end
                && payloads
                    .get(payload)
                    .is_some_and(|region| offset >= region.start && byte_end <= region.end),
            "MP4 chunk {} overlaps or lies outside mdat",
            i + 1
        );
        previous_end = byte_end;
        next_sample = end_sample;
    }
    ensure!(
        next_sample == count,
        "MP4 chunks cover {next_sample} of {count} video samples"
    );
    Ok(())
}
