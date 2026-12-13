//! Logical slots are independent of how the values are stored.
use super::{JsonError, JsonValue};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ops::Deref,
    sync::{Arc, OnceLock},
};

/// Dense values or virtual segments with optional point edits.
///
/// Use [Self::slot] and [Self::entries] for lazy access. Dereferencing to a
/// slice (including indexing and `.iter()`) materializes all slots once and
/// projects holes to [JsonValue::Undefined].
#[derive(Clone, Debug)]
pub struct ArrayElements(Storage);

#[derive(Clone, Debug)]
enum Storage {
    Dense(Arc<Vec<JsonValue>>),
    Virtual(Box<Virtual>),
}

#[derive(Clone, Debug)]
enum Part {
    Values(Arc<Vec<JsonValue>>),
    Holes,
    Repeat(JsonValue),
    Range { first: i64, descending: bool },
}

#[derive(Debug)]
struct Virtual {
    // Exclusive ends, in increasing order. Joins never nest.
    parts: Vec<(usize, Part)>,
    edits: BTreeMap<usize, Option<JsonValue>>,
    // Only APIs requiring a contiguous slice need this projection.
    slice: OnceLock<Vec<JsonValue>>,
}

impl Clone for Virtual {
    fn clone(&self) -> Self {
        Self {
            parts: self.parts.clone(),
            edits: self.edits.clone(),
            slice: OnceLock::new(),
        }
    }
}

impl From<Vec<JsonValue>> for ArrayElements {
    fn from(values: Vec<JsonValue>) -> Self {
        Self(Storage::Dense(Arc::new(values)))
    }
}

impl ArrayElements {
    fn single(len: usize, part: Part) -> Self {
        if len == 0 {
            return Vec::new().into();
        }
        Self(Storage::Virtual(Box::new(Virtual {
            parts: vec![(len, part)],
            edits: BTreeMap::new(),
            slice: OnceLock::new(),
        })))
    }

    pub fn sparse(len: usize) -> Self {
        Self::single(len, Part::Holes)
    }

    pub fn repeat(value: JsonValue, len: usize) -> Self {
        Self::single(len, Part::Repeat(value))
    }

    pub(crate) fn range(first: i64, len: usize) -> Self {
        Self::single(
            len,
            Part::Range {
                first,
                descending: false,
            },
        )
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Storage::Dense(values) => values.len(),
            Storage::Virtual(v) => v.parts.last().unwrap().0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_materialized(&self) -> bool {
        match &self.0 {
            Storage::Dense(_) => true,
            Storage::Virtual(v) => v.slice.get().is_some(),
        }
    }

    /// None denotes a hole or an out-of-bounds index. An explicit undefined is present.
    pub fn slot(&self, index: usize) -> Option<Cow<'_, JsonValue>> {
        let v = match &self.0 {
            Storage::Dense(values) => return values.get(index).map(Cow::Borrowed),
            Storage::Virtual(v) => v,
        };
        if let Some(edit) = v.edits.get(&index) {
            return edit.as_ref().map(Cow::Borrowed);
        }
        let pos = v.parts.partition_point(|(end, _)| *end <= index);
        let (_, part) = v.parts.get(pos)?;
        let offset = index - if pos == 0 { 0 } else { v.parts[pos - 1].0 };
        match part {
            Part::Holes => None,
            Part::Values(values) => Some(Cow::Borrowed(&values[offset])),
            Part::Repeat(value) => Some(Cow::Borrowed(value)),
            Part::Range { first, descending } => {
                let n = if *descending {
                    first - offset as i64
                } else {
                    first + offset as i64
                };
                Some(Cow::Owned(JsonValue::Number(n as f64)))
            }
        }
    }

    /// Replace an existing slot, or leave a hole with None. Never extends the array.
    #[must_use]
    pub fn set_slot(&mut self, index: usize, value: Option<JsonValue>) -> bool {
        if index >= self.len() {
            return false;
        }
        if let Storage::Dense(values) = &mut self.0 {
            if let Some(value) = value {
                Arc::make_mut(values)[index] = value;
                return true;
            }
            *self = Self::single(values.len(), Part::Values(Arc::clone(values)));
        }
        let Storage::Virtual(v) = &mut self.0 else {
            unreachable!()
        };
        v.slice.take();
        v.edits.insert(index, value);
        true
    }

    pub(crate) fn try_for_each_present<E>(
        &self,
        mut visit: impl FnMut(&JsonValue) -> Result<(), E>,
    ) -> Result<(), E> {
        match &self.0 {
            Storage::Dense(values) => values.iter().try_for_each(visit),
            Storage::Virtual(_) => self.entries().try_for_each(|(_, value)| visit(&value)),
        }
    }

    /// Iterate present slots in index order, preserving indices across holes.
    pub fn entries(&self) -> impl Iterator<Item = (usize, Cow<'_, JsonValue>)> {
        let mut index = 0;
        let mut part = 0;
        std::iter::from_fn(move || {
            while index < self.len() {
                if let Storage::Virtual(v) = &self.0 {
                    while index >= v.parts[part].0 {
                        part += 1;
                    }
                    let (end, base) = &v.parts[part];
                    if matches!(base, Part::Holes) {
                        let Some((&next, _)) = v.edits.range(index..*end).next() else {
                            index = *end;
                            continue;
                        };
                        index = next;
                    }
                }
                let current = index;
                index += 1;
                if let Some(value) = self.slot(current) {
                    return Some((current, value));
                }
            }
            None
        })
    }

    /// Copy a half-open interval without expanding ranges, repeats or holes.
    pub fn slice(&self, bounds: std::ops::Range<usize>) -> Option<Self> {
        if bounds.start > bounds.end || bounds.end > self.len() {
            return None;
        }
        if bounds.is_empty() {
            return Some(Vec::new().into());
        }
        let v = match &self.0 {
            Storage::Dense(values) => return Some(values[bounds].to_vec().into()),
            Storage::Virtual(v) => v,
        };
        let mut parts = Vec::new();
        let mut start = 0;
        for (end, base) in &v.parts {
            if start >= bounds.end {
                break;
            }
            if *end > bounds.start {
                let offset = bounds.start.saturating_sub(start);
                let stop = (*end).min(bounds.end);
                let part = match base {
                    Part::Values(values) => {
                        Part::Values(Arc::new(values[offset..stop - start].to_vec()))
                    }
                    Part::Range { first, descending } => Part::Range {
                        first: if *descending {
                            first - offset as i64
                        } else {
                            first + offset as i64
                        },
                        descending: *descending,
                    },
                    other => other.clone(),
                };
                parts.push((stop - bounds.start, part));
            }
            start = *end;
        }
        let edits = v
            .edits
            .range(bounds.clone())
            .map(|(i, item)| (i - bounds.start, item.clone()))
            .collect();
        Some(Self(Storage::Virtual(Box::new(Virtual {
            parts,
            edits,
            slice: OnceLock::new(),
        }))))
    }

    pub fn values(&self) -> impl ExactSizeIterator<Item = Cow<'_, JsonValue>> {
        (0..self.len()).map(|i| self.slot(i).unwrap_or(Cow::Borrowed(&JsonValue::Undefined)))
    }

    pub fn into_vec(self) -> Vec<JsonValue> {
        match self.0 {
            Storage::Dense(values) => Arc::unwrap_or_clone(values),
            Storage::Virtual(mut v) => {
                if let Some(values) = v.slice.take() {
                    return values;
                }
                Self(Storage::Virtual(v))
                    .values()
                    .map(Cow::into_owned)
                    .collect()
            }
        }
    }

    fn extended_len(&self, extra: usize) -> Result<usize, JsonError> {
        self.len()
            .checked_add(extra)
            .ok_or_else(|| JsonError::new("D2014", "Array length overflow"))
    }

    pub(crate) fn push(&mut self, value: JsonValue) -> Result<(), JsonError> {
        let next = self.extended_len(1)?;
        match &mut self.0 {
            Storage::Dense(values) => Arc::make_mut(values).push(value),
            Storage::Virtual(v) => {
                v.slice.take();
                let (end, part) = v.parts.last_mut().unwrap();
                if let Part::Values(values) = part {
                    Arc::make_mut(values).push(value);
                    *end = next;
                    return Ok(());
                }
                v.parts.push((next, Part::Values(Arc::new(vec![value]))));
            }
        }
        Ok(())
    }

    pub(crate) fn range_bounds(&self) -> Option<(f64, f64)> {
        let Storage::Virtual(v) = &self.0 else {
            return None;
        };
        let [(len, Part::Range { first, descending })] = v.parts.as_slice() else {
            return None;
        };
        if !v.edits.is_empty() {
            return None;
        }
        let delta = (*len - 1) as i64;
        if *descending {
            return Some(((first - delta) as f64, *first as f64));
        }
        Some((*first as f64, (first + delta) as f64))
    }

    pub(crate) fn append(&mut self, other: Self) -> Result<(), JsonError> {
        if other.is_empty() {
            return Ok(());
        }
        if self.is_empty() {
            *self = other;
            return Ok(());
        }
        let offset = self.len();
        let end = self.extended_len(other.len())?;
        if let Storage::Dense(values) = &mut self.0 {
            if let Storage::Dense(items) = other.0 {
                Arc::make_mut(values).extend(Arc::unwrap_or_clone(items));
                return Ok(());
            }
            *self = Self::single(offset, Part::Values(Arc::clone(values)));
        }
        let Storage::Virtual(v) = &mut self.0 else {
            unreachable!()
        };
        v.slice.take();
        match other.0 {
            Storage::Dense(items) => v.parts.push((end, Part::Values(items))),
            Storage::Virtual(rhs) => {
                v.parts
                    .extend(rhs.parts.into_iter().map(|(i, p)| (offset + i, p)));
                v.edits
                    .extend(rhs.edits.into_iter().map(|(i, x)| (offset + i, x)));
            }
        }
        Ok(())
    }

    pub fn reverse(&mut self) {
        let len = self.len();
        match &mut self.0 {
            Storage::Dense(values) => Arc::make_mut(values).reverse(),
            Storage::Virtual(v) => {
                v.slice.take();
                let mut start = 0;
                for (end, part) in &mut v.parts {
                    match part {
                        Part::Range { first, descending } => {
                            let delta = (*end - start - 1) as i64;
                            *first = if *descending {
                                *first - delta
                            } else {
                                *first + delta
                            };
                            *descending = !*descending;
                        }
                        Part::Values(values) => Arc::make_mut(values).reverse(),
                        _ => {}
                    }
                    start = std::mem::replace(end, len - start);
                }
                v.parts.reverse();
                v.edits = std::mem::take(&mut v.edits)
                    .into_iter()
                    .map(|(i, x)| (len - 1 - i, x))
                    .collect();
            }
        }
    }

    pub(crate) fn visit_stored_mut(&mut self, mut visit: impl FnMut(&mut JsonValue)) {
        match &mut self.0 {
            Storage::Dense(values) => Arc::make_mut(values).iter_mut().for_each(visit),
            Storage::Virtual(v) => {
                v.slice.take();
                for (_, part) in &mut v.parts {
                    match part {
                        Part::Values(values) => {
                            Arc::make_mut(values).iter_mut().for_each(&mut visit)
                        }
                        Part::Repeat(value) => visit(value),
                        _ => {}
                    }
                }
                v.edits.values_mut().flatten().for_each(visit);
            }
        }
    }
}

impl Deref for ArrayElements {
    type Target = [JsonValue];
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Storage::Dense(values) => values,
            Storage::Virtual(v) => v
                .slice
                .get_or_init(|| self.values().map(Cow::into_owned).collect()),
        }
    }
}

impl PartialEq for ArrayElements {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.entries().eq(other.entries())
    }
}

impl IntoIterator for ArrayElements {
    type Item = JsonValue;
    type IntoIter = std::vec::IntoIter<JsonValue>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a> IntoIterator for &'a ArrayElements {
    type Item = &'a JsonValue;
    type IntoIter = std::slice::Iter<'a, JsonValue>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
