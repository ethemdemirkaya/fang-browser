//! Formatting elements such as `<b>` and `<a>`. Pages often close them in the wrong
//! order; the standard then closes and opens them again so that the text looks as meant.

use super::tables::flag;
use super::{Open, Parser};
use fang_dom::{Attribute, Element, NodeData, NodeId};

/// Longest list of formatting elements, with markers. The oldest entry is dropped when a
/// page opens more. The standard has no limit, but each new paragraph copies the whole
/// list and each end tag searches it.
const MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Start of a table cell or similar, which formatting does not cross.
    Marker,
    Element {
        id: NodeId,
        name: &'static str,
    },
}

impl Entry {
    fn is(&self, node: NodeId) -> bool {
        matches!(self, Entry::Element { id, .. } if *id == node)
    }
}

fn same_attributes(a: &[Attribute], b: &[Attribute]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a == b {
        return true;
    }
    // The order does not matter. Names are unique, so sorting makes equal sets equal.
    let sorted = |attrs: &[Attribute]| {
        let mut list: Vec<(String, Box<str>)> = attrs
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect();
        list.sort_unstable();
        list
    };
    sorted(a) == sorted(b)
}

impl Parser<'_> {
    pub fn push_marker(&mut self) {
        self.push_entry(Entry::Marker);
    }

    fn push_entry(&mut self, entry: Entry) {
        if self.formatting.len() >= MAX_ENTRIES {
            self.formatting.remove(0);
        }
        self.formatting.push(entry);
    }

    /// Removes the entries of a table cell or similar that was closed.
    pub fn clear_to_marker(&mut self) {
        while self
            .formatting
            .pop()
            .is_some_and(|entry| entry != Entry::Marker)
        {}
    }

    /// Entries after the last marker, newest first, with their positions.
    fn recent(&self) -> impl Iterator<Item = (usize, NodeId, &'static str)> + '_ {
        self.formatting
            .iter()
            .enumerate()
            .rev()
            .map_while(|(at, entry)| match entry {
                Entry::Marker => None,
                Entry::Element { id, name } => Some((at, *id, *name)),
            })
    }

    /// The newest open or closed formatting element with this name.
    pub fn find_formatting(&self, wanted: &str) -> Option<(usize, NodeId)> {
        self.recent()
            .find(|(_, _, name)| *name == wanted)
            .map(|(at, id, _)| (at, id))
    }

    fn formatting_position(&self, id: NodeId) -> Option<usize> {
        self.formatting.iter().rposition(|entry| entry.is(id))
    }

    pub fn forget_formatting(&mut self, id: NodeId) {
        self.formatting.retain(|entry| !entry.is(id));
    }

    /// Remembers a formatting element that was just opened.
    pub fn push_formatting(&mut self, id: NodeId) {
        let Some(element) = self.doc.element(id) else {
            return;
        };
        let name = super::known_name(&element.name);
        // Keep at most three equal elements, so that "<b><b><b>..." does not pile up.
        let mut equal = self.recent().filter(|(_, other, other_name)| {
            *other_name == name
                && self
                    .doc
                    .element(*other)
                    .is_some_and(|other| same_attributes(&other.attrs, &element.attrs))
        });
        let third = equal.nth(2).map(|(at, ..)| at);
        drop(equal);
        if let Some(at) = third {
            self.formatting.remove(at);
        }
        self.push_entry(Entry::Element { id, name });
    }

    /// Makes an empty copy of a formatting element. The standard uses the token that
    /// created it; that is the same thing while no script can change attributes.
    fn copy_formatting(&mut self, id: NodeId) -> Element {
        let element = match self.doc.data(id) {
            NodeData::Element(element) => element.clone(),
            _ => Element::new("", Vec::new()),
        };
        let size: usize = element
            .attrs
            .iter()
            .map(|(name, value)| 32 + name.len() + value.len())
            .sum();
        self.copy_budget = self.copy_budget.saturating_sub(96 + size);
        element
    }

    /// Opens formatting elements again that were closed only because their parent was.
    pub fn reconstruct_formatting(&mut self) {
        let first_open = self
            .recent()
            .find(|(_, id, _)| self.position(*id).is_some())
            .map(|(at, ..)| at + 1);
        let start = first_open
            .or(self.recent().last().map(|(at, ..)| at))
            .unwrap_or(self.formatting.len());
        for at in start..self.formatting.len() {
            if self.copy_budget == 0 {
                // Only hostile pages get here. Go on without formatting.
                self.formatting.truncate(at);
                return;
            }
            if let Entry::Element { id, name } = self.formatting[at] {
                let copy = self.copy_formatting(id);
                let id = self.insert_element(copy);
                self.formatting[at] = Entry::Element { id, name };
            }
        }
    }

    /// The "adoption agency algorithm": closes a formatting element that may contain
    /// block elements which stay open. `<b>1<p>2</b>3` becomes `<b>1</b><p><b>2</b>3`.
    pub fn close_formatting(&mut self, name: &str) {
        if let Some(open) = self.current()
            && open.is(name)
            && self.formatting_position(open.id).is_none()
        {
            self.pop();
            return;
        }
        for _ in 0..8 {
            let Some((entry, id)) = self.find_formatting(name) else {
                self.close_other(name);
                return;
            };
            let Some(at) = self.position(id) else {
                self.formatting.remove(entry);
                return;
            };
            if self.in_scope(flag::SCOPE, |open| open.id == id).is_none() {
                return;
            }
            let block = (at + 1..self.stack.len()).find(|i| self.stack[*i].has(flag::SPECIAL));
            let Some(block) = block.filter(|_| self.copy_budget > 0) else {
                self.pop_to(at);
                self.formatting.remove(entry);
                return;
            };
            self.adopt(entry, at, block);
        }
    }

    /// Moves the `block` out of the formatting element at `at`, and puts a copy of the
    /// formatting element inside the block. Both positions are in the stack.
    fn adopt(&mut self, entry: usize, at: usize, block: usize) {
        let formatting = self.stack[at];
        let block_open = self.stack[block];
        let mut bookmark = entry;
        let mut moved = false;
        let mut last = block_open.id;
        // Elements between the two are copied around the block or closed.
        for (round, node) in (at + 1..block).rev().enumerate() {
            let old = self.stack[node].id;
            let mut position = self.formatting_position(old);
            if round >= 3
                && let Some(remove) = position.take()
            {
                self.formatting.remove(remove);
                bookmark -= usize::from(remove < bookmark);
            }
            let Some(position) = position else {
                self.stack.remove(node);
                continue;
            };
            let copy = self.copy_formatting(old);
            let copy = self.doc.create_element(copy);
            self.stack[node].id = copy;
            self.formatting[position] = Entry::Element {
                id: copy,
                name: self.stack[node].name,
            };
            if !moved {
                bookmark = position + 1;
                moved = true;
            }
            self.doc.detach(last);
            self.doc.append(copy, last);
            last = copy;
        }
        self.doc.detach(last);
        self.insert(self.place_in(at - 1), last);

        let copy = self.copy_formatting(formatting.id);
        let copy = self.doc.create_element(copy);
        self.doc.move_children(block_open.id, copy);
        self.doc.append(block_open.id, copy);

        // The old entry can be before or after the bookmark.
        let old = self.formatting_position(formatting.id).unwrap_or(entry);
        self.formatting.remove(old);
        bookmark -= usize::from(old < bookmark);
        let entry = Entry::Element {
            id: copy,
            name: formatting.name,
        };
        self.formatting
            .insert(bookmark.min(self.formatting.len()), entry);
        self.stack.remove(at);
        let below = self
            .position(block_open.id)
            .map_or(self.stack.len(), |b| b + 1);
        let depth = block_open.depth + 1;
        self.stack.insert(
            below,
            Open {
                id: copy,
                depth,
                ..formatting
            },
        );
    }
}
