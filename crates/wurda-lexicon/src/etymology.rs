//! Attribution-preserving etymology, cognate, and descendant tree walks over [`Pack`].

use std::collections::{BTreeSet, VecDeque};

use crate::error::PackError;
use crate::model::{
    DescendantNode, EntryRef, EtymologyLink, EtymologyRelation, ReviewRecord, ReviewStatus,
    SourceRef,
};
use crate::pack::{EtymologyView, Pack};

/// Hard maximum traversal depth for [`Pack::walk_etymology`].
pub const MAX_ETYMOLOGY_WALK_DEPTH: u8 = 16;

/// Hard maximum number of visited entry nodes returned by [`Pack::walk_etymology`].
pub const MAX_ETYMOLOGY_WALK_NODES: usize = 256;

/// Resolved source attribution attached to an etymology link or descendant reflex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSource {
    /// Fact imported from English Wiktionary.
    Wiktionary {
        /// Wiktionary page title.
        page: String,
        /// Canonical Wiktionary page URL.
        url: String,
        /// Wiktionary dump date (`YYYY-MM-DD`).
        dump_date: String,
    },
    /// Fact cited from a scholarly work listed in `works.yaml`.
    Work {
        /// Work key resolved from `STRINGS`.
        work: String,
        /// Page or section locator inside the work.
        locator: String,
    },
    /// Fact attested in an inscription from the corpus.
    Inscription {
        /// Inscription identifier resolved from `STRINGS`.
        inscription: String,
    },
}

/// Resolved review metadata attached to an etymology link or descendant reflex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedReview {
    /// Review status (`Imported`, `Reviewed`, or `Verified`).
    pub status: ReviewStatus,
    /// Optional reviewer identifier resolved from `STRINGS`.
    pub by: Option<String>,
    /// Optional ISO-8601 review date.
    pub date: Option<String>,
}

/// Etymology link with resolved language, source, and review strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEtymologyLink {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Source/cognate language tag.
    pub lang: String,
    /// Linked term text (`None` for bare or descriptive uncertainty markers).
    pub term: Option<String>,
    /// Optional gloss of the linked term.
    pub gloss: Option<String>,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Resolved source attribution.
    pub source: ResolvedSource,
    /// Resolved review attribution.
    pub review: ResolvedReview,
}

/// Nested descendant reflex node with resolved language, source, and review attribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDescendant {
    /// Daughter language code.
    pub lang: String,
    /// Reflex term in the daughter language.
    pub term: String,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Whether this reflex derivation is marked uncertain.
    pub uncertain: bool,
    /// Resolved source attribution.
    pub source: ResolvedSource,
    /// Resolved review attribution.
    pub review: ResolvedReview,
    /// Nested child reflexes derived from this reflex.
    pub children: Vec<ResolvedDescendant>,
}

/// Single visited entry node inside an [`EtymologyWalk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyStep {
    /// Lightweight summary of this visited entry.
    pub entry: EntryRef,
    /// BFS hop depth from the walk root (`0` for the root entry).
    pub depth: u8,
    /// Relation of the link that reached this step (`None` at depth `0`).
    pub via_relation: Option<EtymologyRelation>,
    /// Optional prose etymology summary on this entry.
    pub text: Option<String>,
    /// Outgoing etymology links with resolved attribution.
    pub links: Vec<ResolvedEtymologyLink>,
    /// Nested descendant tree of this entry with resolved attribution.
    pub descendants: Vec<ResolvedDescendant>,
}

/// Bounded, cycle-safe etymology, cognate, and descendant walk rooted at one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyWalk {
    /// Root entry summary (after resolving redirects).
    pub root: EntryRef,
    /// Visited entries in deterministic BFS order starting at `root`.
    pub steps: Vec<EtymologyStep>,
    /// All cognate links encountered across the walked steps with full attribution.
    pub cognates: Vec<ResolvedEtymologyLink>,
    /// Nested descendant reflex tree of `root` with full attribution.
    pub descendants: Vec<ResolvedDescendant>,
    /// `true` if `max_depth` or `MAX_ETYMOLOGY_WALK_NODES` stopped traversal early.
    pub truncated: bool,
    /// `true` if a cycle across linked entries was encountered and skipped.
    pub cycle_detected: bool,
}

impl Pack {
    /// Resolves a [`SourceRef`] into human-readable strings from `STRINGS`.
    pub fn resolve_source(&self, src: &SourceRef) -> Result<ResolvedSource, PackError> {
        Ok(match src {
            SourceRef::Wiktionary(w) => ResolvedSource::Wiktionary {
                page: w.page.clone(),
                url: w.url.clone(),
                dump_date: w.dump_date.clone(),
            },
            SourceRef::Work(w) => {
                let work = self
                    .string(w.work)
                    .ok_or_else(|| {
                        PackError::Archive("work source string ID out of range".to_owned())
                    })?
                    .to_owned();
                ResolvedSource::Work {
                    work,
                    locator: w.locator.clone(),
                }
            }
            SourceRef::Inscription(i) => {
                let inscription = self
                    .string(i.inscription)
                    .ok_or_else(|| {
                        PackError::Archive("inscription source string ID out of range".to_owned())
                    })?
                    .to_owned();
                ResolvedSource::Inscription { inscription }
            }
        })
    }

    /// Resolves a [`ReviewRecord`] into human-readable strings from `STRINGS`.
    pub fn resolve_review(&self, rev: &ReviewRecord) -> Result<ResolvedReview, PackError> {
        let by = rev
            .by
            .map(|id| {
                self.string(id)
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| PackError::Archive("reviewer string ID out of range".to_owned()))
            })
            .transpose()?;
        Ok(ResolvedReview {
            status: rev.status,
            by,
            date: rev.date.clone(),
        })
    }

    /// Walks etymology links, cognates, and descendant trees starting at `id`.
    ///
    /// Follows ID redirects cleanly, guards against cycles across `target_id` links,
    /// bounds depth to `max_depth.min(MAX_ETYMOLOGY_WALK_DEPTH)` and visited steps to
    /// [`MAX_ETYMOLOGY_WALK_NODES`], and preserves source/review attribution on every link
    /// and descendant node.
    pub fn walk_etymology(&self, id: &str, max_depth: u8) -> Result<EtymologyWalk, PackError> {
        let root_idx = self.resolve_lookup_index(id)?;
        let effective_max_depth = max_depth.min(MAX_ETYMOLOGY_WALK_DEPTH);

        let mut visited: BTreeSet<u32> = BTreeSet::new();
        visited.insert(root_idx);
        let mut queue: VecDeque<(u32, u8, Option<EtymologyRelation>)> = VecDeque::new();
        queue.push_back((root_idx, 0, None));

        let mut steps = Vec::new();
        let mut cognates = Vec::new();
        type CognateKey = (String, Option<String>, Option<String>, Option<String>);
        let mut seen_cognates: BTreeSet<CognateKey> = BTreeSet::new();
        let mut truncated = false;
        let mut cycle_detected = false;

        while let Some((entry_idx, depth, via_relation)) = queue.pop_front() {
            if steps.len() >= MAX_ETYMOLOGY_WALK_NODES {
                truncated = true;
                break;
            }
            let entry_view = self.entry_by_index(entry_idx).ok_or_else(|| {
                PackError::Archive("missing entry during etymology walk".to_owned())
            })?;
            let entry_ref = entry_view.to_ref();
            let etym_view = self.etymology_by_index(entry_idx).ok_or_else(|| {
                PackError::Archive("missing etymology section during walk".to_owned())
            })?;
            let owned_etym = etym_view.to_owned()?;
            let links = self.resolve_links(&owned_etym.links)?;
            let descendants = self.build_descendants_tree(&owned_etym.descendants)?;

            for link in &links {
                if link.relation == EtymologyRelation::Cognate {
                    let dedup_key = (
                        link.lang.clone(),
                        link.term.clone(),
                        link.target_id.clone(),
                        link.gloss.clone(),
                    );
                    if seen_cognates.insert(dedup_key) {
                        cognates.push(link.clone());
                    }
                }
                if let Some(target_id) = &link.target_id {
                    match self.resolve_lookup_index(target_id) {
                        Ok(target_idx) => {
                            if visited.contains(&target_idx) {
                                cycle_detected = true;
                            } else if depth < effective_max_depth {
                                if visited.len() >= MAX_ETYMOLOGY_WALK_NODES {
                                    truncated = true;
                                } else {
                                    visited.insert(target_idx);
                                    queue.push_back((target_idx, depth + 1, Some(link.relation)));
                                }
                            } else {
                                truncated = true;
                            }
                        }
                        Err(PackError::NotFound | PackError::Retired) => {}
                        Err(PackError::Archive(_)) => {
                            cycle_detected = true;
                        }
                        Err(other) => return Err(other),
                    }
                }
            }

            steps.push(EtymologyStep {
                entry: entry_ref,
                depth,
                via_relation,
                text: owned_etym.text,
                links,
                descendants,
            });
        }

        let root = steps
            .first()
            .map(|s| s.entry.clone())
            .ok_or_else(|| PackError::Archive("etymology walk produced no root step".to_owned()))?;
        let descendants = steps
            .first()
            .map(|s| s.descendants.clone())
            .unwrap_or_default();

        Ok(EtymologyWalk {
            root,
            steps,
            cognates,
            descendants,
            truncated,
            cycle_detected,
        })
    }

    pub(crate) fn resolve_links(
        &self,
        raw_links: &[EtymologyLink],
    ) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        let mut out = Vec::with_capacity(raw_links.len());
        for link in raw_links {
            let lang = self
                .string(link.lang)
                .ok_or_else(|| {
                    PackError::Archive("etymology link lang string ID invalid".to_owned())
                })?
                .to_owned();
            out.push(ResolvedEtymologyLink {
                relation: link.relation,
                lang,
                term: link.term.clone(),
                gloss: link.gloss.clone(),
                target_id: link.target_id.clone(),
                source: self.resolve_source(&link.source)?,
                review: self.resolve_review(&link.review)?,
            });
        }
        Ok(out)
    }

    pub(crate) fn build_descendants_tree(
        &self,
        flat: &[DescendantNode],
    ) -> Result<Vec<ResolvedDescendant>, PackError> {
        if flat.is_empty() {
            return Ok(Vec::new());
        }
        let mut nodes: Vec<Option<ResolvedDescendant>> = Vec::with_capacity(flat.len());
        for (idx, item) in flat.iter().enumerate() {
            if let Some(p_idx) = item.parent_index
                && (p_idx as usize) >= idx
            {
                return Err(PackError::Archive(
                    "descendant node parent_index must precede child index".to_owned(),
                ));
            }
            let lang = self
                .string(item.lang)
                .ok_or_else(|| PackError::Archive("descendant lang string ID invalid".to_owned()))?
                .to_owned();
            nodes.push(Some(ResolvedDescendant {
                lang,
                term: item.term.clone(),
                target_id: item.target_id.clone(),
                uncertain: item.uncertain,
                source: self.resolve_source(&item.source)?,
                review: self.resolve_review(&item.review)?,
                children: Vec::new(),
            }));
        }

        // Attach children bottom-up so every child attaches after its own descendants.
        let mut roots = Vec::new();
        for idx in (0..flat.len()).rev() {
            let node = nodes[idx]
                .take()
                .ok_or_else(|| PackError::Archive("duplicate descendant take".to_owned()))?;
            if let Some(parent_idx) = flat[idx].parent_index {
                let parent = nodes
                    .get_mut(parent_idx as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        PackError::Archive("missing descendant parent node".to_owned())
                    })?;
                parent.children.push(node);
            } else {
                roots.push(node);
            }
        }

        // Reverse root and child lists because bottom-up attachment pushed them in reverse order.
        roots.reverse();
        fn reverse_children(node: &mut ResolvedDescendant) {
            node.children.reverse();
            for child in &mut node.children {
                reverse_children(child);
            }
        }
        for root in &mut roots {
            reverse_children(root);
        }
        Ok(roots)
    }
}

impl<'a> EtymologyView<'a> {
    /// Returns outgoing etymology links with resolved language, source, and review strings.
    pub fn resolved_links(&self) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        let owned = self.to_owned()?;
        self.pack().resolve_links(&owned.links)
    }

    /// Reconstructs the nested descendant reflex tree with resolved source and review strings.
    pub fn descendants_tree(&self) -> Result<Vec<ResolvedDescendant>, PackError> {
        let owned = self.to_owned()?;
        self.pack().build_descendants_tree(&owned.descendants)
    }
}
