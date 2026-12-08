//! Text range helpers: bounding the visible text, locating a detection in
//! it, measuring it. Every call may cross into the app's process and is
//! bounded by UIA's timeouts; a timeout is reported as `Failure::Timeout`.

use veil_core::Rect;
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::{
    IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit, TextUnit_Character, TextUnit_Line,
    TextUnit_Paragraph,
};

use super::super::uia::bstr;
use super::{Bound, Failure, UIA_E_TIMEOUT, failure};
use crate::apptext::{self, MAX_CHAR_MOVE};

/// The visible range plus the hits at the first and last sample points.
pub(super) type PointsBound = (
    IUIAutomationTextRange,
    IUIAutomationTextRange,
    IUIAutomationTextRange,
);

/// The text visible in an element, bounded by asking which text sits at a few
/// points of its visible area (Chromium's `GetVisibleRanges` walks the whole
/// document; this asks a handful of hit tests). From the start of the
/// earliest line to the end of the latest one found.
pub(super) fn points_range(
    pattern: &IUIAutomationTextPattern,
    visible: Rect,
) -> Result<Option<PointsBound>, Failure> {
    let mut lo: Option<IUIAutomationTextRange> = None;
    let mut hi: Option<IUIAutomationTextRange> = None;
    let points = apptext::sample_points(visible);
    let mut first: Option<IUIAutomationTextRange> = None;
    let mut last: Option<IUIAutomationTextRange> = None;
    for (i, &(x, y)) in points.iter().enumerate() {
        let r = match unsafe { pattern.RangeFromPoint(POINT { x, y }) } {
            Ok(r) => r,
            Err(e) if e.code().0 == UIA_E_TIMEOUT => return Err(Failure::Timeout),
            Err(_) => continue,
        };
        if i == 0 {
            first = Some(r.clone());
        }
        if i + 1 == points.len() {
            last = Some(r.clone());
        }
        let earlier = match &lo {
            None => true,
            Some(l) => {
                unsafe {
                    r.CompareEndpoints(
                        TextPatternRangeEndpoint_Start,
                        l,
                        TextPatternRangeEndpoint_Start,
                    )
                }
                .map_err(|e| failure(&e))?
                    < 0
            }
        };
        if earlier {
            lo = Some(r.clone());
        }
        let later = match &hi {
            None => true,
            Some(h) => {
                unsafe {
                    r.CompareEndpoints(
                        TextPatternRangeEndpoint_End,
                        h,
                        TextPatternRangeEndpoint_End,
                    )
                }
                .map_err(|e| failure(&e))?
                    > 0
            }
        };
        if later {
            hi = Some(r);
        }
    }
    let (Some(lo), Some(hi), Some(first), Some(last)) = (lo, hi, first, last) else {
        return Ok(None);
    };
    unsafe {
        let u = lo.Clone().map_err(|e| failure(&e))?;
        let _ = u.ExpandToEnclosingUnit(TextUnit_Line);
        let after = u
            .CompareEndpoints(
                TextPatternRangeEndpoint_End,
                &hi,
                TextPatternRangeEndpoint_End,
            )
            .map_err(|e| failure(&e))?;
        if after < 0 {
            u.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &hi,
                TextPatternRangeEndpoint_End,
            )
            .map_err(|e| failure(&e))?;
            let _ = u.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Line, 1);
        }
        Ok(Some((u, first, last)))
    }
}

/// Do the first and last sample points still find the same text as when
/// `bound` was made? Then the view hasn't scrolled.
pub(super) fn same_view(
    pattern: &IUIAutomationTextPattern,
    bound: &Bound,
) -> Result<bool, Failure> {
    let points = apptext::sample_points(bound.visible);
    let (Some(&a), Some(&b)) = (points.first(), points.last()) else {
        return Ok(false);
    };
    for ((x, y), old) in [(a, &bound.first.0), (b, &bound.last.0)] {
        let r = match unsafe { pattern.RangeFromPoint(POINT { x, y }) } {
            Ok(r) => r,
            Err(e) if e.code().0 == UIA_E_TIMEOUT => return Err(Failure::Timeout),
            Err(_) => return Ok(false),
        };
        let same = unsafe {
            r.CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                old,
                TextPatternRangeEndpoint_Start,
            )
        }
        .map_err(|e| failure(&e))?;
        if same != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The visible text as one range: from the first visible range's start to
/// the last one's end.
pub(super) fn visible_range(
    pattern: &IUIAutomationTextPattern,
) -> Result<Option<IUIAutomationTextRange>, Failure> {
    unsafe {
        let ranges = pattern.GetVisibleRanges().map_err(|e| failure(&e))?;
        let n = ranges.Length().map_err(|e| failure(&e))?;
        if n <= 0 {
            return Ok(None);
        }
        let first = ranges.GetElement(0).map_err(|e| failure(&e))?;
        let u = first.Clone().map_err(|e| failure(&e))?;
        if n > 1 {
            let last = ranges.GetElement(n - 1).map_err(|e| failure(&e))?;
            u.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &last,
                TextPatternRangeEndpoint_End,
            )
            .map_err(|e| failure(&e))?;
        }
        Ok(Some(u))
    }
}

/// The range for `span`, from a degenerate `cursor` at the start of
/// `span.start.para`. `None` if the provider couldn't move that far.
pub(super) fn locate_in_paragraphs(
    cursor: &IUIAutomationTextRange,
    span: apptext::Span,
) -> Result<Option<IUIAutomationTextRange>, Failure> {
    if span.start.offset as usize > MAX_CHAR_MOVE || span.end.offset as usize > MAX_CHAR_MOVE {
        return Ok(None);
    }
    unsafe {
        let r = cursor.Clone().map_err(|e| failure(&e))?;
        if !move_start(&r, TextUnit_Character, span.start.offset)? {
            return Ok(None);
        }
        // `r` is degenerate at the detection's start.
        if span.end.para == span.start.para {
            let len = span.end.offset.saturating_sub(span.start.offset);
            if !move_end(&r, TextUnit_Character, len)? {
                return Ok(None);
            }
        } else {
            let end = cursor.Clone().map_err(|e| failure(&e))?;
            if !move_start(&end, TextUnit_Paragraph, span.end.para - span.start.para)?
                || !move_start(&end, TextUnit_Character, span.end.offset)?
            {
                return Ok(None);
            }
            r.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &end,
                TextPatternRangeEndpoint_Start,
            )
            .map_err(|e| failure(&e))?;
        }
        Ok(Some(r))
    }
}

/// The range [start, end) counted in characters from the start of `range`.
pub(super) fn locate_flat(
    range: &IUIAutomationTextRange,
    start: u32,
    end: u32,
) -> Result<Option<IUIAutomationTextRange>, Failure> {
    unsafe {
        let r = range.Clone().map_err(|e| failure(&e))?;
        r.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &r,
            TextPatternRangeEndpoint_Start,
        )
        .map_err(|e| failure(&e))?;
        if !move_start(&r, TextUnit_Character, start)?
            || !move_end(&r, TextUnit_Character, end.saturating_sub(start))?
        {
            return Ok(None);
        }
        Ok(Some(r))
    }
}

/// Move the start endpoint forward (a degenerate range moves whole).
pub(super) fn move_start(
    r: &IUIAutomationTextRange,
    unit: TextUnit,
    count: u32,
) -> Result<bool, Failure> {
    if count == 0 {
        return Ok(true);
    }
    let want = count as i32;
    let moved = unsafe { r.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, unit, want) }
        .map_err(|e| failure(&e))?;
    Ok(moved == want)
}

pub(super) fn move_end(
    r: &IUIAutomationTextRange,
    unit: TextUnit,
    count: u32,
) -> Result<bool, Failure> {
    if count == 0 {
        return Ok(true);
    }
    let want = count as i32;
    let moved = unsafe { r.MoveEndpointByUnit(TextPatternRangeEndpoint_End, unit, want) }
        .map_err(|e| failure(&e))?;
    Ok(moved == want)
}

/// Does the range hold the expected text? (Never logged.)
pub(super) fn reads_as(
    r: &IUIAutomationTextRange,
    expected: &str,
    max: i32,
) -> Result<bool, Failure> {
    let got = unsafe { r.GetText(max) }.map_err(|e| failure(&e))?;
    Ok(apptext::same_text(expected, &bstr(&got)))
}

/// `GetBoundingRectangles` as desktop rects (physical pixels: this thread is
/// per-monitor DPI aware v2).
pub(super) fn bounding_rects(r: &IUIAutomationTextRange) -> windows::core::Result<Vec<Rect>> {
    let psa = unsafe { r.GetBoundingRectangles() }?;
    Ok(apptext::rects_from_doubles(&take_doubles(psa)))
}

/// Copy a SAFEARRAY of doubles and free it.
pub(super) fn take_doubles(psa: *mut SAFEARRAY) -> Vec<f64> {
    if psa.is_null() {
        return Vec::new();
    }
    unsafe {
        let mut out = Vec::new();
        if let (Ok(lb), Ok(ub)) = (SafeArrayGetLBound(psa, 1), SafeArrayGetUBound(psa, 1)) {
            let n = (ub - lb + 1).clamp(0, 4 * 4096) as usize;
            let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
            if n > 0 && SafeArrayAccessData(psa, &mut data).is_ok() && !data.is_null() {
                out = std::slice::from_raw_parts(data as *const f64, n).to_vec();
                let _ = SafeArrayUnaccessData(psa);
            }
        }
        let _ = SafeArrayDestroy(psa);
        out
    }
}
