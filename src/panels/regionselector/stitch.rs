use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;

pub const MAX_LINES: usize = 16_384;
pub const MAX_BYTES: usize = 128 * 1024 * 1024;
const CHANNELS: usize = 3;
const MAX_MISSES: u32 = 8;
const MIN_FRAME_SIDE: usize = 32;
const MIN_MATCHED_LINES: usize = 6;
const MIN_MATCH_PERCENT: usize = 60;
const MAX_REPEATS: usize = 4;
const MAX_SHIFT_CANDIDATES: usize = 8;
const MARGIN_PERCENT: usize = 8;
const SEGMENT_PIXELS: usize = 64;
const MIN_NOISE_LINES: usize = 4;
const NOISE_DIVISOR: usize = 16;
const PREVIEW_SAMPLES: usize = 3;

#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Start,
    Growth(usize),
    Revisit,
    Standstill,
    Mismatch,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    const BOTH: [Axis; 2] = [Axis::Vertical, Axis::Horizontal];

    fn index(self) -> usize {
        self as usize
    }

    fn extent(self, width: usize, height: usize) -> usize {
        match self {
            Axis::Vertical => height,
            Axis::Horizontal => width,
        }
    }

    fn cross_extent(self, width: usize, height: usize) -> usize {
        self.extent(height, width)
    }

    fn pixel_index(self, width: usize, along: usize, across: usize) -> usize {
        match self {
            Axis::Vertical => along * width + across,
            Axis::Horizontal => across * width + along,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Start,
    End,
}

struct Lines {
    segment_count: usize,
    hashes: Vec<u64>,
    positions: HashMap<u64, Vec<usize>>,
    static_mask: Vec<bool>,
}

impl Lines {
    fn new(hashes: Vec<u64>, segment_count: usize, static_mask: Vec<bool>) -> Self {
        let mut positions: HashMap<u64, Vec<usize>> = HashMap::new();
        for (index, hash) in hashes.iter().enumerate() {
            positions
                .entry(*hash)
                .or_default()
                .push(index / segment_count);
        }
        Lines {
            segment_count,
            hashes,
            positions,
            static_mask,
        }
    }
}

struct Candidate {
    axis: Axis,
    hashes: Vec<u64>,
    changed: Vec<usize>,
}

#[derive(Default)]
struct CoverDetector {
    static_mask: Vec<bool>,
    match_counts: Vec<u16>,
    mismatch_counts: Vec<u16>,
}

impl CoverDetector {
    fn new(pixel_count: usize) -> Self {
        CoverDetector {
            static_mask: vec![true; pixel_count],
            match_counts: vec![0; pixel_count],
            mismatch_counts: vec![0; pixel_count],
        }
    }

    fn observe(
        &mut self,
        frame: &Frame,
        previous_frame: &Frame,
        axis: Axis,
        lines: Range<usize>,
        shift: isize,
    ) {
        let (pixels, _) = frame.pixels.as_chunks::<CHANNELS>();
        let (previous_pixels, _) = previous_frame.pixels.as_chunks::<CHANNELS>();
        for ((is_static, pixel), previous_pixel) in
            self.static_mask.iter_mut().zip(pixels).zip(previous_pixels)
        {
            *is_static &= pixel == previous_pixel;
        }
        let cross = axis.cross_extent(frame.width, frame.height);
        for frame_line in lines.clone() {
            let Some(partner_line) = frame_line
                .checked_add_signed(shift)
                .filter(|partner_line| lines.contains(partner_line))
            else {
                continue;
            };
            for across in 0..cross {
                let pixel = axis.pixel_index(frame.width, frame_line, across);
                let partner = axis.pixel_index(frame.width, partner_line, across);
                let is_match = pixels[pixel] == previous_pixels[partner];
                let counts = if is_match {
                    &mut self.match_counts
                } else {
                    &mut self.mismatch_counts
                };
                let is_one_sided =
                    !is_match && self.static_mask[pixel] != self.static_mask[partner];
                for target in [pixel, partner] {
                    if !is_one_sided || self.static_mask[target] {
                        counts[target] = counts[target].saturating_add(1);
                    }
                }
            }
        }
    }

    fn is_covered(&self, pixel: usize) -> bool {
        self.mismatch_counts[pixel] > self.match_counts[pixel]
    }

    fn can_replace(&self, pixel: usize, source: usize) -> bool {
        !self.is_covered(pixel)
            && (self.is_covered(source) || self.static_mask[source] && !self.static_mask[pixel])
    }
}

struct CanvasLine {
    pixels: Vec<u8>,
    source_line: usize,
    unconfirmed_mask: Vec<u64>,
    is_fixed: bool,
}

impl CanvasLine {
    fn new(frame: &Frame, axis: Axis, frame_line: usize, is_fixed: bool) -> Self {
        let cross = axis.cross_extent(frame.width, frame.height);
        let fill_word = if is_fixed { 0 } else { u64::MAX };
        CanvasLine {
            pixels: take_lines(frame, axis, frame_line, frame_line + 1),
            source_line: frame_line,
            unconfirmed_mask: vec![fill_word; cross.div_ceil(64)],
            is_fixed,
        }
    }

    fn merge(&mut self, frame: &Frame, axis: Axis, frame_line: usize, detector: &CoverDetector) {
        if self.unconfirmed_mask.iter().all(|&word| word == 0) {
            return;
        }
        for across in 0..self.pixels.len() / CHANNELS {
            let (word, bit) = (across / 64, 1 << (across % 64));
            if self.unconfirmed_mask[word] & bit == 0 {
                continue;
            }
            let pixel = axis.pixel_index(frame.width, frame_line, across);
            let source = axis.pixel_index(frame.width, self.source_line, across);
            let stored_pixel = &mut self.pixels[across * CHANNELS..][..CHANNELS];
            let current_pixel = &frame.pixels[pixel * CHANNELS..][..CHANNELS];
            let is_confirmed = stored_pixel == current_pixel
                && !detector.is_covered(pixel)
                && !detector.static_mask[pixel];
            if detector.can_replace(pixel, source) {
                stored_pixel.copy_from_slice(current_pixel);
            } else if !is_confirmed {
                continue;
            }
            self.unconfirmed_mask[word] &= !bit;
        }
    }

    fn fill_unseen(
        &mut self,
        axis: Axis,
        width: usize,
        detector: &CoverDetector,
        neighbor: Option<&CanvasLine>,
    ) {
        let count = self.pixels.len() / CHANNELS;
        let unseen_mask: Vec<bool> = (0..count)
            .map(|across| {
                self.unconfirmed_mask[across / 64] & 1 << (across % 64) != 0
                    && detector.is_covered(axis.pixel_index(width, self.source_line, across))
            })
            .collect();
        if !unseen_mask.contains(&true) {
            return;
        }
        if let Some(neighbor) = neighbor.filter(|neighbor| !neighbor.is_fixed) {
            for (across, _) in unseen_mask
                .iter()
                .enumerate()
                .filter(|(_, is_unseen)| **is_unseen)
            {
                self.pixels[across * CHANNELS..][..CHANNELS]
                    .copy_from_slice(&neighbor.pixels[across * CHANNELS..][..CHANNELS]);
            }
            return;
        }
        if !unseen_mask.contains(&false) {
            return;
        }
        let mut fill_sources: Vec<Option<usize>> = vec![None; count];
        let mut seen_index = None;
        for across in 0..count {
            if !unseen_mask[across] {
                seen_index = Some(across);
            }
            fill_sources[across] = seen_index;
        }
        let mut seen_index = None;
        for across in (0..count).rev() {
            if !unseen_mask[across] {
                seen_index = Some(across);
                continue;
            }
            fill_sources[across] = match (fill_sources[across], seen_index) {
                (Some(lower_index), Some(upper_index))
                    if upper_index - across < across - lower_index =>
                {
                    Some(upper_index)
                }
                (lower_index, upper_index) => lower_index.or(upper_index),
            };
        }
        for (across, fill_source) in fill_sources.into_iter().enumerate() {
            if let Some(fill_source) = fill_source.filter(|_| unseen_mask[across]) {
                self.pixels.copy_within(
                    fill_source * CHANNELS..(fill_source + 1) * CHANNELS,
                    across * CHANNELS,
                );
            }
        }
    }
}

pub struct Stitcher {
    max_lines: usize,
    max_bytes: usize,
    width: usize,
    height: usize,
    line_limit: usize,
    axis: Option<Axis>,
    first_frame: Option<Frame>,
    previous_frame: Option<Frame>,
    cover_detector: CoverDetector,
    header: Vec<u8>,
    header_count: usize,
    content: VecDeque<CanvasLine>,
    origin: isize,
    anchor: isize,
    previous: [Option<Lines>; 2],
    grown_side: Side,
    has_moved: bool,
    miss_count: u32,
}

impl Stitcher {
    pub fn new() -> Self {
        Self::with_limits(MAX_LINES, MAX_BYTES)
    }

    pub fn with_limits(max_lines: usize, max_bytes: usize) -> Self {
        Stitcher {
            max_lines,
            max_bytes,
            width: 0,
            height: 0,
            line_limit: 0,
            axis: None,
            first_frame: None,
            previous_frame: None,
            cover_detector: CoverDetector::default(),
            header: Vec::new(),
            header_count: 0,
            content: VecDeque::new(),
            origin: 0,
            anchor: 0,
            previous: [None, None],
            grown_side: Side::End,
            has_moved: false,
            miss_count: 0,
        }
    }

    pub fn axis(&self) -> Axis {
        self.axis.unwrap_or(Axis::Vertical)
    }

    pub fn size(&self) -> (usize, usize) {
        let count = self.line_count();
        match self.axis() {
            Axis::Vertical => (self.width, count),
            Axis::Horizontal => (count, self.height),
        }
    }

    pub fn has_moved(&self) -> bool {
        self.has_moved
    }

    pub fn has_lost_track(&self) -> bool {
        self.miss_count >= MAX_MISSES
    }

    pub fn is_full(&self) -> bool {
        self.width > 0 && self.line_count() >= self.line_limit
    }

    fn line_bytes(&self) -> usize {
        self.axis().cross_extent(self.width, self.height) * CHANNELS
    }

    fn line_count(&self) -> usize {
        match &self.first_frame {
            Some(frame) => frame.pixels.len() / (frame.width * CHANNELS),
            None => {
                self.header
                    .len()
                    .checked_div(self.line_bytes())
                    .unwrap_or(0)
                    + self.content.len()
            }
        }
    }

    pub fn reject(&mut self) -> Outcome {
        self.miss_count += 1;
        Outcome::Mismatch
    }

    pub fn push(&mut self, frame: Frame) -> Outcome {
        if self.is_full() {
            return Outcome::Limit;
        }
        if frame.width < MIN_FRAME_SIDE
            || frame.height < MIN_FRAME_SIDE
            || frame.pixels.len() != frame.width * frame.height * CHANNELS
        {
            return self.reject();
        }
        if self.width == 0 {
            return self.start(frame);
        }
        if frame.width != self.width || frame.height != self.height {
            return self.reject();
        }
        let mut candidates: Vec<Candidate> = self
            .axis
            .map_or(Axis::BOTH.to_vec(), |axis| vec![axis])
            .into_iter()
            .filter_map(|axis| {
                let previous = self.previous[axis.index()].as_ref()?;
                let hashes = hash_lines(&frame, axis);
                let changed = (0..hashes.len())
                    .filter(|&index| hashes[index] != previous.hashes[index])
                    .collect();
                Some(Candidate {
                    axis,
                    hashes,
                    changed,
                })
            })
            .collect();
        if candidates
            .iter()
            .all(|candidate| candidate.changed.is_empty())
        {
            self.miss_count = 0;
            return Outcome::Standstill;
        }
        let best = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                let previous = self.previous[candidate.axis.index()].as_ref()?;
                let (shift, matched_count) =
                    find_shift(&candidate.hashes, &candidate.changed, previous)?;
                Some((matched_count, Reverse(candidate.axis.index()), index, shift))
            })
            .max();
        let Some((_, _, index, shift)) = best else {
            let is_noise = candidates.iter().any(|candidate| {
                let segment_count = count_segments(candidate.axis, self.width, self.height);
                let extent = candidate.hashes.len() / segment_count;
                let changed_line_count = candidate
                    .changed
                    .chunk_by(|first, second| first / segment_count == second / segment_count)
                    .count();
                changed_line_count <= MIN_NOISE_LINES.max(extent / NOISE_DIVISOR)
            });
            if is_noise {
                self.miss_count = 0;
                return Outcome::Standstill;
            }
            if !self.has_moved {
                return self.start(frame);
            }
            return self.reject();
        };
        let candidate = candidates.swap_remove(index);
        self.place(frame, candidate, shift)
    }

    fn start(&mut self, mut frame: Frame) -> Outcome {
        self.width = frame.width;
        self.height = frame.height;
        self.line_limit = self.limit_for(Axis::Vertical);
        self.axis = None;
        self.header.clear();
        self.header_count = 0;
        self.content.clear();
        self.has_moved = false;
        self.previous = Axis::BOTH.map(|axis| {
            let hashes = hash_lines(&frame, axis);
            let static_mask = vec![true; hashes.len()];
            Some(Lines::new(
                hashes,
                count_segments(axis, frame.width, frame.height),
                static_mask,
            ))
        });
        self.previous_frame = Some(frame.clone());
        let count = frame.height.min(self.line_limit);
        frame.pixels.truncate(count * frame.width * CHANNELS);
        frame.height = count;
        self.first_frame = Some(frame);
        self.miss_count = 0;
        if self.is_full() {
            Outcome::Limit
        } else {
            Outcome::Start
        }
    }

    fn limit_for(&self, axis: Axis) -> usize {
        let line_bytes = axis.cross_extent(self.width, self.height) * CHANNELS;
        self.max_lines.min(self.max_bytes / line_bytes).max(1)
    }

    fn lock(&mut self, axis: Axis, header_count: usize, content_end: usize) {
        let Some(first_frame) = self.first_frame.take() else {
            return;
        };
        self.axis = Some(axis);
        self.line_limit = self.limit_for(axis);
        self.previous[1 - axis.index()] = None;
        self.cover_detector = CoverDetector::new(self.width * self.height);
        self.header = take_lines(&first_frame, axis, 0, header_count);
        self.header_count = header_count;
        self.content = (header_count..content_end)
            .map(|line| CanvasLine::new(&first_frame, axis, line, true))
            .collect();
        self.origin = header_count as isize;
        self.anchor = 0;
        self.has_moved = true;
    }

    fn place(&mut self, frame: Frame, candidate: Candidate, shift: isize) -> Outcome {
        let axis = candidate.axis;
        let Some(previous) = &self.previous[axis.index()] else {
            return self.reject();
        };
        let segment_count = previous.segment_count;
        let (leading_count, footer_count) = count_unchanged_edges(&candidate.hashes, previous);
        let static_mask = compute_static_mask(&candidate.hashes, previous);
        let content_end = candidate.hashes.len() / segment_count - footer_count;
        if !self.has_moved {
            self.lock(axis, leading_count, content_end);
        }
        let header_count = self.header_count;
        let new_top = self.anchor + shift;
        let end = self.origin + self.content.len() as isize;
        let lower = header_count.min(content_end);
        let clamp = |position: isize| position.clamp(lower as isize, content_end as isize) as usize;
        if let Some(previous_frame) = &self.previous_frame {
            self.cover_detector
                .observe(&frame, previous_frame, axis, lower..content_end, shift);
        }
        let append_from = clamp(end - new_top);
        let prepend_to = clamp(self.origin - new_top);
        for frame_line in lower..content_end {
            let Some(line) = usize::try_from(new_top + frame_line as isize - self.origin)
                .ok()
                .and_then(|index| self.content.get_mut(index))
            else {
                continue;
            };
            line.merge(&frame, axis, frame_line, &self.cover_detector);
        }
        let room = self.line_limit.saturating_sub(self.line_count());
        let append_count = (content_end - append_from).min(room);
        let prepend_count = (prepend_to - lower).min(room - append_count);
        for frame_line in append_from..append_from + append_count {
            let line = CanvasLine::new(&frame, axis, frame_line, false);
            self.content.push_back(line);
        }
        if append_count > 0 {
            self.grown_side = Side::End;
        }
        for frame_line in (prepend_to - prepend_count..prepend_to).rev() {
            let line = CanvasLine::new(&frame, axis, frame_line, false);
            self.content.push_front(line);
        }
        if prepend_count > 0 {
            self.origin -= prepend_count as isize;
            self.grown_side = Side::Start;
        }
        self.anchor = new_top;
        self.previous[axis.index()] =
            Some(Lines::new(candidate.hashes, segment_count, static_mask));
        self.previous_frame = Some(frame);
        self.miss_count = 0;
        match (self.is_full(), append_count + prepend_count) {
            (true, _) => Outcome::Limit,
            (false, 0) => Outcome::Revisit,
            (false, count) => Outcome::Growth(count),
        }
    }

    fn collect_lines(&self) -> Vec<&[u8]> {
        if self.width == 0 {
            return Vec::new();
        }
        if let Some(frame) = &self.first_frame {
            return frame.pixels.chunks_exact(frame.width * CHANNELS).collect();
        }
        self.header
            .chunks_exact(self.line_bytes())
            .chain(self.content.iter().map(|line| line.pixels.as_slice()))
            .collect()
    }

    pub fn build_preview(&self, max_width: usize, max_height: usize) -> Option<Frame> {
        let lines = self.collect_lines();
        if lines.is_empty() || max_width == 0 || max_height == 0 {
            return None;
        }
        let axis = self.axis();
        let (along_max, cross_max) = match axis {
            Axis::Vertical => (max_height, max_width),
            Axis::Horizontal => (max_width, max_height),
        };
        let cross = lines[0].len() / CHANNELS;
        let out_cross = cross.min(cross_max);
        let scale = out_cross as f64 / cross as f64;
        let shown = lines.len().min((along_max as f64 / scale) as usize).max(1);
        let out_along = ((shown as f64 * scale).round() as usize).max(1);
        let first = match self.grown_side {
            Side::Start => 0,
            Side::End => lines.len() - shown,
        };
        let (out_width, out_height) = match axis {
            Axis::Vertical => (out_cross, out_along),
            Axis::Horizontal => (out_along, out_cross),
        };
        let mut pixels = vec![0u8; out_width * out_height * CHANNELS];
        for along in 0..out_along {
            let top = first + along * shown / out_along;
            let bottom = (first + (along + 1) * shown / out_along).max(top + 1);
            for across in 0..out_cross {
                let left = across * cross / out_cross;
                let right = ((across + 1) * cross / out_cross).max(left + 1);
                let (x, y) = match axis {
                    Axis::Vertical => (across, along),
                    Axis::Horizontal => (along, across),
                };
                for channel in 0..CHANNELS {
                    let mut sum = 0usize;
                    for sample_along in 0..PREVIEW_SAMPLES {
                        let line = lines[top + (bottom - top) * sample_along / PREVIEW_SAMPLES];
                        for sample_across in 0..PREVIEW_SAMPLES {
                            let position = left + (right - left) * sample_across / PREVIEW_SAMPLES;
                            sum += line[position * CHANNELS + channel] as usize;
                        }
                    }
                    pixels[(y * out_width + x) * CHANNELS + channel] =
                        (sum / (PREVIEW_SAMPLES * PREVIEW_SAMPLES)) as u8;
                }
            }
        }
        Some(Frame {
            width: out_width,
            height: out_height,
            pixels,
        })
    }

    pub fn into_frame(mut self) -> Option<Frame> {
        if let Some(frame) = self.first_frame {
            return (frame.height > 0).then_some(frame);
        }
        let count = self.line_count();
        let line_bytes = self.line_bytes();
        if count == 0 {
            return None;
        }
        let (axis, width, height) = (self.axis(), self.width, self.height);
        let lines = self.content.make_contiguous();
        let fixed_start = lines.iter().position(|line| line.is_fixed).unwrap_or(0);
        for index in (0..fixed_start).rev() {
            let (head, tail) = lines.split_at_mut(index + 1);
            head[index].fill_unseen(axis, width, &self.cover_detector, tail.first());
        }
        for index in fixed_start..lines.len() {
            let (head, tail) = lines.split_at_mut(index);
            tail[0].fill_unseen(axis, width, &self.cover_detector, head.last());
        }
        let mut lines = self.header;
        for line in self.content {
            lines.extend_from_slice(&line.pixels);
        }
        Some(match axis {
            Axis::Vertical => Frame {
                width,
                height: count,
                pixels: lines,
            },
            Axis::Horizontal => {
                let mut pixels = Vec::with_capacity(lines.len());
                for y in 0..height {
                    for x in 0..count {
                        let start = x * line_bytes + y * CHANNELS;
                        pixels.extend_from_slice(&lines[start..start + CHANNELS]);
                    }
                }
                Frame {
                    width: count,
                    height,
                    pixels,
                }
            }
        })
    }
}

fn take_lines(frame: &Frame, axis: Axis, first: usize, last: usize) -> Vec<u8> {
    match axis {
        Axis::Vertical => {
            let row_bytes = frame.width * CHANNELS;
            frame.pixels[first * row_bytes..last * row_bytes].to_vec()
        }
        Axis::Horizontal => {
            let mut lines = Vec::with_capacity((last - first) * frame.height * CHANNELS);
            for x in first..last {
                for y in 0..frame.height {
                    let start = (y * frame.width + x) * CHANNELS;
                    lines.extend_from_slice(&frame.pixels[start..start + CHANNELS]);
                }
            }
            lines
        }
    }
}

fn count_segments(axis: Axis, width: usize, height: usize) -> usize {
    let cross = axis.cross_extent(width, height);
    (cross - cross * MARGIN_PERCENT / 100).div_ceil(SEGMENT_PIXELS)
}

fn hash_lines(frame: &Frame, axis: Axis) -> Vec<u64> {
    match axis {
        Axis::Vertical => hash_rows(frame),
        Axis::Horizontal => hash_columns(frame),
    }
}

fn hash_rows(frame: &Frame) -> Vec<u64> {
    let margin = frame.width * MARGIN_PERCENT / 100;
    let end_byte = (frame.width - margin) * CHANNELS;
    let row_bytes = frame.width * CHANNELS;
    frame
        .pixels
        .chunks_exact(row_bytes)
        .flat_map(|row| hash_segments(&row[..end_byte]))
        .collect()
}

fn hash_columns(frame: &Frame) -> Vec<u64> {
    let margin = frame.height * MARGIN_PERCENT / 100;
    let mut column = Vec::with_capacity((frame.height - margin) * CHANNELS);
    (0..frame.width)
        .flat_map(|x| {
            column.clear();
            for y in 0..frame.height - margin {
                let start = (y * frame.width + x) * CHANNELS;
                column.extend_from_slice(&frame.pixels[start..start + CHANNELS]);
            }
            hash_segments(&column).collect::<Vec<u64>>()
        })
        .collect()
}

fn hash_segments(line: &[u8]) -> impl Iterator<Item = u64> {
    line.chunks(SEGMENT_PIXELS * CHANNELS)
        .enumerate()
        .map(|(index, segment)| hash_segment(segment, index as u64))
}

fn hash_segment(segment: &[u8], seed: u64) -> u64 {
    const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;
    let mut hash = (0xcbf2_9ce4_8422_2325u64 ^ seed).wrapping_mul(MULTIPLIER);
    let (words, remainder) = segment.as_chunks::<8>();
    for word in words {
        let value = u64::from_le_bytes(*word);
        hash = (hash.rotate_left(5) ^ value).wrapping_mul(MULTIPLIER);
    }
    for byte in remainder {
        hash = (hash.rotate_left(5) ^ u64::from(*byte)).wrapping_mul(MULTIPLIER);
    }
    hash
}

fn count_unchanged_edges(hashes: &[u64], previous: &Lines) -> (usize, usize) {
    let unchanged_lines = hashes
        .chunks_exact(previous.segment_count)
        .zip(previous.hashes.chunks_exact(previous.segment_count))
        .map(|(line, previous_line)| line == previous_line);
    let leading_count = unchanged_lines
        .clone()
        .take_while(|&is_unchanged| is_unchanged)
        .count();
    let trailing_count = unchanged_lines
        .rev()
        .take_while(|&is_unchanged| is_unchanged)
        .count();
    (leading_count, trailing_count)
}

fn compute_static_mask(hashes: &[u64], previous: &Lines) -> Vec<bool> {
    previous
        .static_mask
        .iter()
        .zip(hashes.iter().zip(&previous.hashes))
        .map(|(&is_static, (hash, previous_hash))| is_static && hash == previous_hash)
        .collect()
}

fn find_shift(
    hashes: &[u64],
    changed_segments: &[usize],
    previous: &Lines,
) -> Option<(isize, usize)> {
    let segment_count = previous.segment_count;
    let (leading_count, trailing_count) = count_unchanged_edges(hashes, previous);
    let static_mask = compute_static_mask(hashes, previous);
    let line_count = hashes.len() / segment_count;
    let content_lines = leading_count..line_count - trailing_count;
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for &index in changed_segments {
        let Some(positions) = previous.positions.get(&hashes[index]) else {
            continue;
        };
        if positions.len() > MAX_REPEATS {
            continue;
        }
        for &position in positions {
            *votes
                .entry(position as isize - (index / segment_count) as isize)
                .or_default() += 1;
        }
    }
    let mut shift_votes: Vec<(isize, usize)> = votes.into_iter().collect();
    shift_votes
        .sort_by_key(|&(shift, count)| Reverse((count, Reverse(shift.unsigned_abs()), shift)));
    let accepted_shifts: Vec<(isize, usize)> = shift_votes
        .into_iter()
        .take(MAX_SHIFT_CANDIDATES)
        .filter_map(|(shift, _)| {
            let (mut matched_count, mut compared_count) = (0, 0);
            let (mut matched_line_count, mut last_matched_line) = (0, None);
            for &index in changed_segments {
                let line = index / segment_count;
                let Some(partner) = line
                    .checked_add_signed(shift)
                    .filter(|&partner| partner < line_count)
                else {
                    continue;
                };
                let previous_hash =
                    previous.hashes[partner * segment_count + index % segment_count];
                compared_count += 1;
                if previous_hash == hashes[index] {
                    matched_count += 1;
                    matched_line_count += usize::from(last_matched_line != Some(line));
                    last_matched_line = Some(line);
                }
            }
            (matched_line_count >= MIN_MATCHED_LINES
                && matched_count * 100 >= compared_count * MIN_MATCH_PERCENT)
                .then_some((shift, matched_count))
        })
        .collect();
    let line_match_counts: Vec<Vec<Option<usize>>> = accepted_shifts
        .iter()
        .map(|&(shift, _)| {
            content_lines
                .clone()
                .map(|line| {
                    let partner = line
                        .checked_add_signed(shift)
                        .filter(|partner| content_lines.contains(partner))?;
                    Some(
                        (0..segment_count)
                            .filter(|&segment| {
                                let index = line * segment_count + segment;
                                !static_mask[index]
                                    && hashes[index]
                                        == previous.hashes[partner * segment_count + segment]
                            })
                            .count(),
                    )
                })
                .collect()
        })
        .collect();
    let count_losses = |index: usize| {
        line_match_counts
            .iter()
            .filter(|rival_counts| {
                let (own_total, rival_total) = line_match_counts[index]
                    .iter()
                    .zip(*rival_counts)
                    .filter_map(|(&own_count, &rival_count)| own_count.zip(rival_count))
                    .fold(
                        (0, 0),
                        |(own_total, rival_total), (own_count, rival_count)| {
                            (own_total + own_count, rival_total + rival_count)
                        },
                    );
                rival_total > own_total
            })
            .count()
    };
    (0..accepted_shifts.len())
        .max_by_key(|&index| {
            let (shift, matched_count) = accepted_shifts[index];
            (
                Reverse(count_losses(index)),
                matched_count,
                Reverse(shift.unsigned_abs()),
            )
        })
        .map(|index| accepted_shifts[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 40;
    const FRAME_HEIGHT: usize = 100;

    fn generate_row(seed: u64) -> Vec<u8> {
        let mut state = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (0..WIDTH * CHANNELS)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 56) as u8
            })
            .collect()
    }

    fn generate_rows(seed: u64, count: usize) -> Vec<Vec<u8>> {
        (0..count as u64)
            .map(|index| generate_row(seed + index))
            .collect()
    }

    fn build_frame(rows: &[Vec<u8>]) -> Frame {
        Frame {
            width: WIDTH,
            height: rows.len(),
            pixels: rows.concat(),
        }
    }

    fn capture(page: &[Vec<u8>], offset: usize) -> Frame {
        build_frame(&page[offset..offset + FRAME_HEIGHT])
    }

    fn read_canvas(stitcher: Stitcher) -> Vec<Vec<u8>> {
        let frame = stitcher.into_frame().unwrap();
        frame
            .pixels
            .chunks(WIDTH * CHANNELS)
            .map(<[u8]>::to_vec)
            .collect()
    }

    const WIDE_WIDTH: usize = 100;
    const PAGE_COLUMNS: usize = 4;

    fn build_column_frame(columns: &[Vec<u8>]) -> Frame {
        let pixels = (0..WIDTH)
            .flat_map(|y| {
                columns
                    .iter()
                    .flat_map(move |column| column[y * CHANNELS..(y + 1) * CHANNELS].to_vec())
            })
            .collect();
        Frame {
            width: columns.len(),
            height: WIDTH,
            pixels,
        }
    }

    fn capture_columns(page: &[Vec<u8>], offset: usize) -> Frame {
        build_column_frame(&page[offset..offset + WIDE_WIDTH])
    }

    fn read_columns(stitcher: Stitcher) -> Vec<Vec<u8>> {
        let frame = stitcher.into_frame().unwrap();
        (0..frame.width)
            .map(|x| {
                (0..frame.height)
                    .flat_map(|y| {
                        frame.pixels[(y * frame.width + x) * CHANNELS..][..CHANNELS].to_vec()
                    })
                    .collect()
            })
            .collect()
    }

    fn generate_grid(count: usize) -> Vec<Vec<u8>> {
        (0..count as u64)
            .map(|row| {
                (0..PAGE_COLUMNS as u64)
                    .flat_map(|part| generate_row(row * 10 + part * 1_000_000 + 1))
                    .collect()
            })
            .collect()
    }

    fn crop(grid: &[Vec<u8>], x: usize, y: usize, width: usize, height: usize) -> Frame {
        let pixels = grid[y..y + height]
            .iter()
            .flat_map(|row| row[x * CHANNELS..(x + width) * CHANNELS].to_vec())
            .collect();
        Frame {
            width,
            height,
            pixels,
        }
    }

    fn push_all(
        stitcher: &mut Stitcher,
        offsets: &[usize],
        capture: impl Fn(usize) -> Frame,
    ) -> Vec<Outcome> {
        offsets
            .iter()
            .map(|&offset| stitcher.push(capture(offset)))
            .collect()
    }

    #[test]
    fn scrolling_down_rebuilds_the_page_from_overlapping_frames() {
        let mut page = generate_rows(1, 300);
        for blank in &mut page[120..160] {
            *blank = vec![255; WIDTH * CHANNELS];
        }
        let mut stitcher = Stitcher::new();
        let outcomes: Vec<Outcome> = [0, 30, 70, 150, 200]
            .into_iter()
            .map(|offset| stitcher.push(capture(&page, offset)))
            .collect();
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(40),
                Outcome::Growth(80),
                Outcome::Growth(50),
            ]
        );
        assert!(read_canvas(stitcher) == page);
    }

    #[test]
    fn lines_that_differ_only_at_their_start_are_matched() {
        let page: Vec<Vec<u8>> = generate_rows(1, 300)
            .into_iter()
            .map(|mut line| {
                line[2 * CHANNELS..].fill(0);
                line
            })
            .collect();
        let mut vertical_stitcher = Stitcher::new();
        let outcomes = push_all(&mut vertical_stitcher, &[0, 30, 60], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        assert!(read_canvas(vertical_stitcher) == page[..160]);

        let mut horizontal_stitcher = Stitcher::new();
        let outcomes = push_all(&mut horizontal_stitcher, &[0, 30, 60], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        assert!(read_columns(horizontal_stitcher) == page[..160]);
    }

    #[test]
    fn a_header_and_a_footer_that_stay_in_place_are_not_repeated() {
        let page = generate_rows(1, 300);
        let header = generate_rows(5000, 8);
        let footer = generate_rows(6000, 8);
        let build_barred_frame = |offset: usize| {
            build_frame(&[&header[..], &page[offset..offset + 84], &footer[..]].concat())
        };
        let mut stitcher = Stitcher::new();
        for offset in [0, 30, 60, 100] {
            assert_ne!(
                stitcher.push(build_barred_frame(offset)),
                Outcome::Mismatch,
                "{offset}"
            );
        }
        let expected_rows = [&header[..], &page[..184]].concat();
        assert!(read_canvas(stitcher) == expected_rows);
    }

    #[test]
    fn a_frame_without_movement_adds_nothing() {
        let page = generate_rows(1, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        assert_eq!(stitcher.push(capture(&page, 0)), Outcome::Standstill);
        let mut blinking_rows = page[..FRAME_HEIGHT].to_vec();
        blinking_rows[40] = generate_row(9000);
        blinking_rows[41] = generate_row(9001);
        assert_eq!(
            stitcher.push(build_frame(&blinking_rows)),
            Outcome::Standstill
        );
        assert_eq!(stitcher.size().1, FRAME_HEIGHT);
        assert!(!stitcher.has_moved());
    }

    #[test]
    fn a_highlight_that_moves_on_a_still_wide_page_adds_nothing() {
        let highlight = generate_grid(1).remove(0);
        let build_highlighted_frame = |top: usize| {
            let mut rows = vec![vec![0; highlight.len()]; FRAME_HEIGHT];
            rows[top..top + 2].fill(highlight.clone());
            Frame {
                width: highlight.len() / CHANNELS,
                height: FRAME_HEIGHT,
                pixels: rows.concat(),
            }
        };
        let mut stitcher = Stitcher::new();
        stitcher.push(build_highlighted_frame(40));
        assert_eq!(
            stitcher.push(build_highlighted_frame(60)),
            Outcome::Standstill
        );
    }

    #[test]
    fn a_frame_that_matches_nothing_is_rejected_and_the_next_match_carries_on() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        stitcher.push(capture(&page, 20));
        assert_eq!(stitcher.push(capture(&other, 0)), Outcome::Mismatch);
        assert_eq!(stitcher.size().1, 120);
        assert_eq!(stitcher.push(capture(&page, 40)), Outcome::Growth(20));
        assert_eq!(stitcher.size().1, 140);
    }

    #[test]
    fn a_frame_that_matches_nothing_before_any_growth_becomes_the_new_start() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        for seed in 0..MAX_MISSES as u64 * 2 {
            let unrelated = generate_rows(80_000 + seed * 1_000, FRAME_HEIGHT);
            assert_eq!(stitcher.push(build_frame(&unrelated)), Outcome::Start);
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&other, 0));
        assert_eq!(stitcher.push(capture(&other, 40)), Outcome::Growth(40));
        assert!(read_canvas(stitcher) == other[..140]);
    }

    #[test]
    fn the_stitcher_gives_up_after_consecutive_misses_and_a_match_resets_the_count() {
        let page = generate_rows(1, 200);
        let other = generate_rows(70_000, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        stitcher.push(capture(&page, 10));
        for _ in 0..MAX_MISSES - 1 {
            stitcher.push(capture(&other, 0));
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&page, 20));
        for _ in 0..MAX_MISSES - 1 {
            stitcher.push(capture(&other, 0));
        }
        assert!(!stitcher.has_lost_track());
        stitcher.push(capture(&other, 0));
        assert!(stitcher.has_lost_track());
    }

    #[test]
    fn scrolling_back_does_not_repeat_rows() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes: Vec<Outcome> = [0, 60, 20, 100]
            .into_iter()
            .map(|offset| stitcher.push(capture(&page, offset)))
            .collect();
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(60),
                Outcome::Revisit,
                Outcome::Growth(40),
            ]
        );
        assert!(read_canvas(stitcher) == page[..200]);
    }

    #[test]
    fn the_stitched_height_stops_at_the_row_cap_and_at_the_byte_cap() {
        let page = generate_rows(1, 300);
        let row_bytes = WIDTH * CHANNELS;
        for mut stitcher in [
            Stitcher::with_limits(150, usize::MAX),
            Stitcher::with_limits(usize::MAX, 150 * row_bytes),
        ] {
            assert_eq!(stitcher.push(capture(&page, 0)), Outcome::Start);
            assert_eq!(stitcher.push(capture(&page, 60)), Outcome::Limit);
            assert_eq!(stitcher.size().1, 150);
            assert!(stitcher.is_full());
            assert_eq!(stitcher.push(capture(&page, 100)), Outcome::Limit);
            assert!(read_canvas(stitcher) == page[..150]);
        }
    }

    #[test]
    fn a_frame_of_another_size_is_rejected() {
        let page = generate_rows(1, 200);
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&page, 0));
        assert_eq!(stitcher.push(build_frame(&page[..60])), Outcome::Mismatch);
        assert_eq!(stitcher.push(build_frame(&page[..10])), Outcome::Mismatch);
        assert_eq!(stitcher.size().1, FRAME_HEIGHT);
    }

    #[test]
    fn the_preview_shows_the_last_rows_and_never_enlarges() {
        let rows: Vec<Vec<u8>> = (0..FRAME_HEIGHT)
            .map(|index| vec![index as u8 * 2; WIDTH * CHANNELS])
            .collect();
        let mut stitcher = Stitcher::new();
        assert!(stitcher.build_preview(20, 10).is_none());
        stitcher.push(build_frame(&rows));
        let full_preview = stitcher.build_preview(1000, 1000).unwrap();
        assert_eq!(
            (full_preview.width, full_preview.height),
            (WIDTH, FRAME_HEIGHT)
        );
        let small_preview = stitcher.build_preview(20, 10).unwrap();
        assert_eq!((small_preview.width, small_preview.height), (20, 10));
        assert!(
            small_preview.pixels[0] >= 160,
            "{}",
            small_preview.pixels[0]
        );
        let bottom_value = small_preview.pixels[(9 * 20) * CHANNELS];
        assert!((190..=198).contains(&bottom_value), "{bottom_value}");
    }

    #[test]
    fn scrolling_up_prepends_the_rows_above_the_start() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[150, 120, 80], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(40)]
        );
        assert_eq!(stitcher.size(), (WIDTH, 170));
        assert!(read_canvas(stitcher) == page[80..250]);
    }

    #[test]
    fn scrolling_back_and_forth_on_one_axis_adds_each_row_once() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[100, 130, 90, 140, 60, 100], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(10),
                Outcome::Growth(10),
                Outcome::Growth(30),
                Outcome::Revisit,
            ]
        );
        assert!(read_canvas(stitcher) == page[60..240]);
    }

    #[test]
    fn a_header_stays_on_top_when_scrolling_up() {
        let page = generate_rows(1, 300);
        let header = generate_rows(5000, 8);
        let build_headed_frame =
            |offset: usize| build_frame(&[&header[..], &page[offset..offset + 92]].concat());
        let mut stitcher = Stitcher::new();
        for offset in [100, 70, 40] {
            assert_ne!(stitcher.push(build_headed_frame(offset)), Outcome::Mismatch);
        }
        assert!(read_canvas(stitcher) == [&header[..], &page[40..192]].concat());
    }

    #[test]
    fn identical_rows_at_the_top_of_later_frames_are_not_taken_for_a_header() {
        let mut page = generate_rows(1, 300);
        for blank in &mut page[150..190] {
            *blank = vec![255; WIDTH * CHANNELS];
        }
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[160, 195, 165, 155], |offset| {
            capture(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(35),
                Outcome::Revisit,
                Outcome::Growth(5),
            ]
        );
        assert!(read_canvas(stitcher) == page[155..295]);
    }

    #[test]
    fn scrolling_right_and_left_builds_a_wide_image() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[100, 130, 70, 150, 110], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(
            outcomes,
            [
                Outcome::Start,
                Outcome::Growth(30),
                Outcome::Growth(30),
                Outcome::Growth(20),
                Outcome::Revisit,
            ]
        );
        assert_eq!(stitcher.axis(), Axis::Horizontal);
        assert_eq!(stitcher.size(), (180, WIDTH));
        assert!(read_columns(stitcher) == page[70..250]);
    }

    #[test]
    fn a_repeating_table_scrolls_by_the_shift_that_matches_every_line() {
        let page: Vec<Vec<u8>> = (0..300u64)
            .map(|x| {
                let (cell, offset) = (x / 4, x % 4);
                let label = match offset {
                    2 => cell / 10,
                    3 => cell % 10,
                    _ => 0,
                };
                generate_row(1 + offset * 1_000 + label)
            })
            .collect();
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 60], |offset| {
            capture_columns(&page, offset)
        });
        assert_eq!(outcomes, [Outcome::Start, Outcome::Growth(60)]);
        assert!(read_columns(stitcher) == page[..160]);
    }

    #[test]
    fn a_left_strip_stays_in_place_and_a_right_strip_is_left_out() {
        let page = generate_rows(1, 300);
        let left_strip = generate_rows(5000, 8);
        let right_strip = generate_rows(6000, 8);
        let build_stripped_frame = |offset: usize| {
            build_column_frame(
                &[
                    &left_strip[..],
                    &page[offset..offset + 84],
                    &right_strip[..],
                ]
                .concat(),
            )
        };
        let mut stitcher = Stitcher::new();
        for offset in [0, 30, 60, 100] {
            assert_ne!(
                stitcher.push(build_stripped_frame(offset)),
                Outcome::Mismatch
            );
        }
        assert!(read_columns(stitcher) == [&left_strip[..], &page[..184]].concat());
    }

    #[test]
    fn the_first_movement_locks_the_axis_and_the_other_axis_matches_nothing() {
        let grid = generate_grid(300);
        let mut vertical = Stitcher::new();
        vertical.push(crop(&grid, 0, 0, 40, 100));
        assert_eq!(
            vertical.push(crop(&grid, 0, 30, 40, 100)),
            Outcome::Growth(30)
        );
        assert_eq!(
            vertical.push(crop(&grid, 10, 30, 40, 100)),
            Outcome::Mismatch
        );
        assert_eq!(vertical.size(), (40, 130));
        assert_eq!(
            vertical.push(crop(&grid, 0, 60, 40, 100)),
            Outcome::Growth(30)
        );

        let mut horizontal = Stitcher::new();
        horizontal.push(crop(&grid, 0, 0, 100, 40));
        assert_eq!(
            horizontal.push(crop(&grid, 30, 0, 100, 40)),
            Outcome::Growth(30)
        );
        assert_eq!(
            horizontal.push(crop(&grid, 30, 10, 100, 40)),
            Outcome::Mismatch
        );
        assert_eq!(horizontal.size(), (130, 40));
        assert_eq!(
            horizontal.push(crop(&grid, 60, 0, 100, 40)),
            Outcome::Growth(30)
        );
        assert!(!horizontal.has_lost_track());
    }

    #[test]
    fn the_wide_image_stops_at_the_column_cap() {
        let page = generate_rows(1, 300);
        let mut stitcher = Stitcher::with_limits(150, usize::MAX);
        assert_eq!(stitcher.push(capture_columns(&page, 0)), Outcome::Start);
        assert_eq!(stitcher.push(capture_columns(&page, 60)), Outcome::Limit);
        assert_eq!(stitcher.size(), (150, WIDTH));
        assert!(read_columns(stitcher) == page[..150]);
    }

    #[test]
    fn the_preview_shows_the_end_that_grew_and_fits_a_wide_image_in_its_box() {
        let rows: Vec<Vec<u8>> = (0..240)
            .map(|index| vec![index as u8; WIDTH * CHANNELS])
            .collect();
        let mut stitcher = Stitcher::new();
        stitcher.push(capture(&rows, 100));
        stitcher.push(capture(&rows, 60));
        let top = stitcher.build_preview(1000, 20).unwrap();
        assert!((60..=80).contains(&top.pixels[0]), "{}", top.pixels[0]);
        stitcher.push(capture(&rows, 130));
        let bottom = stitcher.build_preview(1000, 20).unwrap();
        let last = bottom.pixels[(bottom.height - 1) * bottom.width * CHANNELS];
        assert!(last >= 210, "{last}");

        let columns: Vec<Vec<u8>> = (0..300)
            .map(|index| vec![index as u8; WIDTH * CHANNELS])
            .collect();
        let mut wide = Stitcher::new();
        wide.push(capture_columns(&columns, 0));
        wide.push(capture_columns(&columns, 40));
        let preview = wide.build_preview(50, 20).unwrap();
        assert_eq!((preview.width, preview.height), (50, 20));
    }

    fn read_pixel(grid: &[Vec<u8>], x: usize, y: usize) -> &[u8] {
        &grid[y][x * CHANNELS..][..CHANNELS]
    }

    fn generate_static_pixel(x: usize, y: usize) -> Vec<u8> {
        generate_row(90_000 + y as u64)[(x % WIDTH) * CHANNELS..][..CHANNELS].to_vec()
    }

    fn cover(mut frame: Frame, [left, top, width, height]: [usize; 4]) -> Frame {
        for y in top..top + height {
            for x in left..left + width {
                frame.pixels[(y * frame.width + x) * CHANNELS..][..CHANNELS]
                    .copy_from_slice(&generate_static_pixel(x, y));
            }
        }
        frame
    }

    fn build_expected_frame(
        width: usize,
        height: usize,
        pixel: impl Fn(usize, usize) -> Vec<u8>,
    ) -> Frame {
        Frame {
            width,
            height,
            pixels: (0..height)
                .flat_map(|y| (0..width).flat_map(|x| pixel(x, y)).collect::<Vec<u8>>())
                .collect(),
        }
    }

    fn assert_frames_equal(frame: Frame, expected_frame: Frame) {
        assert_eq!(
            (frame.width, frame.height),
            (expected_frame.width, expected_frame.height)
        );
        assert!(frame.pixels == expected_frame.pixels);
    }

    #[test]
    fn a_full_length_static_strip_appears_only_in_the_first_frame() {
        let grid = generate_grid(300);
        let mut vertical = Stitcher::new();
        let outcomes = push_all(&mut vertical, &[0, 30, 60], |offset| {
            cover(crop(&grid, 0, offset, 160, 100), [0, 0, 12, 100])
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        let expected_frame = build_expected_frame(160, 160, |x, y| match (x < 12, y < 100) {
            (true, true) => generate_static_pixel(x, y),
            (true, false) => read_pixel(&grid, 12, 100).to_vec(),
            (false, _) => read_pixel(&grid, x, y).to_vec(),
        });
        assert_frames_equal(vertical.into_frame().unwrap(), expected_frame);

        let mut horizontal = Stitcher::new();
        let outcomes = push_all(&mut horizontal, &[0, 30, 60], |offset| {
            cover(crop(&grid, offset, 0, 100, 200), [0, 0, 100, 10])
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        let expected_frame = build_expected_frame(160, 200, |x, y| match (x < 100, y < 10) {
            (true, true) => generate_static_pixel(x, y),
            (false, true) => read_pixel(&grid, 100, 10).to_vec(),
            (_, false) => read_pixel(&grid, x, y).to_vec(),
        });
        assert_frames_equal(horizontal.into_frame().unwrap(), expected_frame);
    }

    #[test]
    fn a_floating_box_stays_where_the_first_frame_shows_it() {
        let grid = generate_grid(300);
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 30, 60], |offset| {
            cover(crop(&grid, 0, offset, 160, 100), [20, 10, 40, 40])
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        let expected_frame = build_expected_frame(160, 160, |x, y| {
            if (20..60).contains(&x) && (10..50).contains(&y) {
                generate_static_pixel(x, y)
            } else {
                read_pixel(&grid, x, y).to_vec()
            }
        });
        assert_frames_equal(stitcher.into_frame().unwrap(), expected_frame);
    }

    #[test]
    fn content_under_a_floating_box_comes_from_the_frames_that_see_it() {
        let grid = generate_grid(300);
        let mut vertical = Stitcher::new();
        let outcomes = push_all(&mut vertical, &[100, 70, 40], |offset| {
            cover(crop(&grid, 0, offset, 160, 100), [20, 10, 40, 40])
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        let expected_frame = build_expected_frame(160, 160, |x, y| {
            let canvas_y = y + 40;
            let is_box_column = (20..60).contains(&x);
            match canvas_y {
                110..150 if is_box_column => generate_static_pixel(x, canvas_y - 100),
                80..90 if is_box_column => read_pixel(&grid, x, 90).to_vec(),
                50..70 if is_box_column => read_pixel(&grid, x, 70).to_vec(),
                _ => read_pixel(&grid, x, canvas_y).to_vec(),
            }
        });
        assert_frames_equal(vertical.into_frame().unwrap(), expected_frame);

        let mut horizontal = Stitcher::new();
        let outcomes = push_all(&mut horizontal, &[60, 30, 0], |offset| {
            cover(crop(&grid, offset, 0, 100, 200), [10, 20, 40, 40])
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(30), Outcome::Growth(30)]
        );
        let expected_frame = build_expected_frame(160, 200, |x, y| {
            let is_box_row = (20..60).contains(&y);
            match x {
                70..110 if is_box_row => generate_static_pixel(x - 60, y),
                40..50 if is_box_row => read_pixel(&grid, 50, y).to_vec(),
                10..30 if is_box_row => read_pixel(&grid, 30, y).to_vec(),
                _ => read_pixel(&grid, x, y).to_vec(),
            }
        });
        assert_frames_equal(horizontal.into_frame().unwrap(), expected_frame);
    }

    #[test]
    fn a_box_that_appears_late_keeps_the_content_captured_before_it() {
        let grid = generate_grid(400);
        let offsets: Vec<usize> = (0..=300).step_by(10).collect();
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &offsets, |offset| {
            let frame = crop(&grid, 0, offset, 160, 100);
            if offset < 100 {
                frame
            } else {
                cover(frame, [20, 80, 40, 20])
            }
        });
        assert!(
            outcomes[1..]
                .iter()
                .all(|outcome| *outcome == Outcome::Growth(10))
        );
        let mut frame = stitcher.into_frame().unwrap();
        assert_eq!((frame.width, frame.height), (160, 400));
        frame.pixels.truncate(160 * 190 * CHANNELS);
        frame.height = 190;
        assert_frames_equal(frame, crop(&grid, 0, 0, 160, 190));
    }

    fn generate_labeled_grid() -> Vec<Vec<u8>> {
        let grid = generate_grid(30);
        (0..300)
            .map(|y| {
                let mut row = grid[y % 30].clone();
                if (10..14).contains(&(y % 30)) {
                    row[64 * CHANNELS..72 * CHANNELS]
                        .copy_from_slice(&generate_row(50_000 + y as u64)[..8 * CHANNELS]);
                }
                row
            })
            .collect()
    }

    #[test]
    fn a_grid_whose_rows_differ_only_in_a_label_is_not_repeated() {
        let page = generate_labeled_grid();
        let footer: Vec<Vec<u8>> = (0..8)
            .map(|y| generate_grid(70).swap_remove(60 + y))
            .collect();
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 20, 40], |offset| {
            let rows = [&page[offset..offset + 92], &footer[..]].concat();
            crop(&rows, 0, 0, 160, 100)
        });
        assert_eq!(
            outcomes,
            [Outcome::Start, Outcome::Growth(20), Outcome::Growth(20)]
        );
        assert_frames_equal(stitcher.into_frame().unwrap(), crop(&page, 0, 0, 160, 132));
    }

    #[test]
    fn a_tooltip_at_one_edge_does_not_make_a_grid_repeat() {
        let page = generate_labeled_grid();
        let tooltip: Vec<Vec<u8>> = (0..10)
            .map(|y| generate_grid(80).swap_remove(70 + y))
            .collect();
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 20], |offset| {
            let mut rows = page[offset..offset + 100].to_vec();
            if offset > 0 {
                rows.splice(..10, tooltip.iter().cloned());
            }
            crop(&rows, 0, 0, 160, 100)
        });
        assert_eq!(outcomes, [Outcome::Start, Outcome::Growth(20)]);
        assert_frames_equal(stitcher.into_frame().unwrap(), crop(&page, 0, 0, 160, 120));
    }

    #[test]
    fn a_static_panel_with_repeating_rows_does_not_make_a_grid_repeat() {
        let page = generate_labeled_grid();
        let build_panel_frame = |offset: usize| {
            let mut frame = crop(&page, 0, offset, 160, 100);
            for y in 0..100 {
                let seed = 70_000 + y as u64 % 25;
                let panel_row = [generate_row(seed), generate_row(seed + 1_000)].concat();
                frame.pixels[y * 160 * CHANNELS..][..64 * CHANNELS]
                    .copy_from_slice(&panel_row[..64 * CHANNELS]);
            }
            frame
        };
        let mut stitcher = Stitcher::new();
        let outcomes = push_all(&mut stitcher, &[0, 20], build_panel_frame);
        assert_eq!(outcomes, [Outcome::Start, Outcome::Growth(20)]);
        let first_frame = build_panel_frame(0);
        let expected_frame = build_expected_frame(160, 120, |x, y| match (x < 64, y < 100) {
            (_, true) => first_frame.pixels[(y * 160 + x) * CHANNELS..][..CHANNELS].to_vec(),
            (true, false) => read_pixel(&page, 64, 100).to_vec(),
            (false, false) => read_pixel(&page, x, y).to_vec(),
        });
        assert_frames_equal(stitcher.into_frame().unwrap(), expected_frame);
    }
}
