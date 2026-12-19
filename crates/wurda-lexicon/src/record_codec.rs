//! Format 2.0 compact LEB128 varint codecs for `ENTRIES`, `FORMS`, `ETYM`, and `ETYM_NODES`.

use crate::codec::{
    EtymNodeId, ReviewId, RuneKeyRef, SliceReader, SourceId, arch_err, cap_vec, push_count,
};
use crate::error::PackError;
use crate::format::encode_varint_u32;
use crate::model::{
    AffixKind, EtymologyRelation, FormOrigin, Gender, NameKind, OverrideKind, Pos, Position,
    StringId,
};

/// Compact fact value paired with source and review table IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2Fact<T> {
    /// Underlying fact value.
    pub value: T,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Compact gloss record inside a [`V2Sense`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V2Gloss {
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Gloss text in `STRINGS`.
    pub text: StringId,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Compact sense record inside a [`V2EntryRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2Sense {
    /// Sense identifier in `STRINGS`.
    pub id: StringId,
    /// Ordered glosses attached to this sense.
    pub glosses: Vec<V2Gloss>,
    /// Usage tags in `STRINGS`.
    pub tags: Vec<StringId>,
}

/// Compact morphological override record inside a [`V2EntryRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V2FormOverride {
    /// Override behavior kind.
    pub kind: OverrideKind,
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Optional override form text in `STRINGS`.
    pub form: Option<StringId>,
    /// Reference into `SOURCES`.
    pub source: SourceId,
    /// Reference into `REVIEWS`.
    pub review: ReviewId,
}

/// Compact name or name-element metadata inside a [`V2EntryRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2NameData {
    /// Whether this entry is a full name or compounding element.
    pub kind: NameKind,
    /// Attested compounding positions.
    pub positions: Vec<Position>,
    /// Optional compounding stem in `STRINGS`.
    pub compounding_stem: Option<StringId>,
    /// Optional grammatical gender.
    pub gender: Option<Gender>,
    /// Source references in `SOURCES`.
    pub sources: Vec<SourceId>,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
}

/// Compact Wiktionary table form kept for builder comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V2WiktionaryForm {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Form text in `STRINGS`.
    pub form: StringId,
}

/// Compact Format 2.0 dictionary entry record stored in `ENTRIES`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2EntryRecord {
    /// Stable entry ID in `STRINGS`.
    pub id: StringId,
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Headword lemma in `STRINGS`.
    pub lemma: StringId,
    /// Part of speech.
    pub pos: Pos,
    /// Optional affix kind (valid only when `pos == Pos::X`).
    pub affix: Option<AffixKind>,
    /// Optional grammatical gender fact.
    pub gender: Option<V2Fact<Gender>>,
    /// Optional Morphology class ID fact in `STRINGS`.
    pub class: Option<V2Fact<StringId>>,
    /// Optional principal-part stems fact in `STRINGS`.
    pub stems: Option<V2Fact<Vec<StringId>>>,
    /// Per-slot morphological overrides.
    pub overrides: Vec<V2FormOverride>,
    /// Ordered senses for this entry.
    pub senses: Vec<V2Sense>,
    /// Optional name metadata.
    pub name: Option<V2NameData>,
    /// Wiktionary table forms for comparison.
    pub wiktionary_forms: Vec<V2WiktionaryForm>,
    /// Rune keys spelling the lemma.
    pub rune_keys: Vec<RuneKeyRef>,
    /// Entry-level source references (must be non-empty).
    pub sources: Vec<SourceId>,
    /// Entry-level review reference.
    pub review: ReviewId,
}

/// Compact inflected form row stored in `FORMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2FormRow {
    /// Morphological slot identifier in `STRINGS`.
    pub slot: StringId,
    /// Inflected form text in `STRINGS`.
    pub form: StringId,
    /// Origin of this form row.
    pub origin: FormOrigin,
    /// Rune keys spelling this form.
    pub rune_keys: Vec<RuneKeyRef>,
}

/// Compact per-entry forms record stored in `FORMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2EntryForms {
    /// Ordered form rows for the entry.
    pub rows: Vec<V2FormRow>,
}

/// Compact etymology edge stored inside [`V2EntryEtymology`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V2EtymologyLink {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Language code in `STRINGS`.
    pub lang: StringId,
    /// Optional term in `STRINGS`.
    pub term: Option<StringId>,
    /// Optional gloss in `STRINGS`.
    pub gloss: Option<StringId>,
    /// Optional target entry ID in `STRINGS`.
    pub target_id: Option<StringId>,
    /// Source reference in `SOURCES`.
    pub source: SourceId,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
}

/// Compact per-entry etymology record stored in `ETYM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V2EntryEtymology {
    /// Optional prose etymology text in `STRINGS`.
    pub text: Option<StringId>,
    /// Outgoing etymology links.
    pub links: Vec<V2EtymologyLink>,
    /// Root descendant DAG node IDs in `ETYM_NODES`.
    pub root_nodes: Vec<EtymNodeId>,
}

/// Hash-consed shared descendant DAG node stored in `ETYM_NODES`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct V2DescendantNode {
    /// Daughter language code in `STRINGS`.
    pub lang: StringId,
    /// Reflex term in `STRINGS`.
    pub term: StringId,
    /// Optional target entry ID in `STRINGS`.
    pub target_id: Option<StringId>,
    /// Whether this reflex derivation is marked uncertain.
    pub uncertain: bool,
    /// Own source if different from owning entry's `sources[0]`, else `None`.
    pub own_source: Option<SourceId>,
    /// Review reference in `REVIEWS`.
    pub review: ReviewId,
    /// Ordered child node IDs (each strictly less than this node's ID).
    pub children: Vec<EtymNodeId>,
}

fn read_src_id(r: &mut SliceReader<'_>) -> Result<SourceId, PackError> {
    Ok(SourceId(r.vu32()?))
}
fn read_rev_id(r: &mut SliceReader<'_>) -> Result<ReviewId, PackError> {
    Ok(ReviewId(r.vu32()?))
}
fn read_rune_keys(r: &mut SliceReader<'_>) -> Result<Vec<RuneKeyRef>, PackError> {
    let count = r.vu32()?;
    let mut out = cap_vec(count, r.rem() / 2);
    for _ in 0..count {
        out.push(RuneKeyRef {
            prefix: r.sid()?,
            body: r.sid()?,
        });
    }
    Ok(out)
}
fn push_rune_keys(keys: &[RuneKeyRef], out: &mut Vec<u8>) -> Result<(), PackError> {
    push_count(keys.len(), out)?;
    for rk in keys {
        encode_varint_u32(rk.prefix.0, out);
        encode_varint_u32(rk.body.0, out);
    }
    Ok(())
}

fn pos_to_u8(p: Pos) -> u8 {
    match p {
        Pos::Noun => 0,
        Pos::Propn => 1,
        Pos::Verb => 2,
        Pos::Adj => 3,
        Pos::Adv => 4,
        Pos::Pron => 5,
        Pos::Det => 6,
        Pos::Num => 7,
        Pos::Adp => 8,
        Pos::Cconj => 9,
        Pos::Part => 10,
        Pos::Intj => 11,
        Pos::X => 12,
    }
}
fn pos_from_u8(v: u8) -> Result<Pos, PackError> {
    Ok(match v {
        0 => Pos::Noun,
        1 => Pos::Propn,
        2 => Pos::Verb,
        3 => Pos::Adj,
        4 => Pos::Adv,
        5 => Pos::Pron,
        6 => Pos::Det,
        7 => Pos::Num,
        8 => Pos::Adp,
        9 => Pos::Cconj,
        10 => Pos::Part,
        11 => Pos::Intj,
        12 => Pos::X,
        _ => return Err(arch_err("invalid Pos discriminant")),
    })
}
fn affix_to_u8(a: AffixKind) -> u8 {
    match a {
        AffixKind::Prefix => 0,
        AffixKind::Suffix => 1,
    }
}
fn affix_from_u8(v: u8) -> Result<AffixKind, PackError> {
    match v {
        0 => Ok(AffixKind::Prefix),
        1 => Ok(AffixKind::Suffix),
        _ => Err(arch_err("invalid AffixKind discriminant")),
    }
}
fn gender_to_u8(g: Gender) -> u8 {
    match g {
        Gender::Masc => 0,
        Gender::Fem => 1,
        Gender::Neut => 2,
    }
}
fn gender_from_u8(v: u8) -> Result<Gender, PackError> {
    match v {
        0 => Ok(Gender::Masc),
        1 => Ok(Gender::Fem),
        2 => Ok(Gender::Neut),
        _ => Err(arch_err("invalid Gender discriminant")),
    }
}
fn override_to_u8(k: OverrideKind) -> u8 {
    match k {
        OverrideKind::Form => 0,
        OverrideKind::Addition => 1,
        OverrideKind::Defective => 2,
        OverrideKind::FullTable => 3,
    }
}
fn override_from_u8(v: u8) -> Result<OverrideKind, PackError> {
    match v {
        0 => Ok(OverrideKind::Form),
        1 => Ok(OverrideKind::Addition),
        2 => Ok(OverrideKind::Defective),
        3 => Ok(OverrideKind::FullTable),
        _ => Err(arch_err("invalid OverrideKind discriminant")),
    }
}
fn position_to_u8(p: Position) -> u8 {
    match p {
        Position::First => 0,
        Position::Second => 1,
    }
}
fn position_from_u8(v: u8) -> Result<Position, PackError> {
    match v {
        0 => Ok(Position::First),
        1 => Ok(Position::Second),
        _ => Err(arch_err("invalid Position discriminant")),
    }
}
fn origin_to_u8(o: FormOrigin) -> u8 {
    match o {
        FormOrigin::Generated => 0,
        FormOrigin::Overridden => 1,
        FormOrigin::Wiktionary => 2,
        FormOrigin::Curated => 3,
    }
}
fn origin_from_u8(v: u8) -> Result<FormOrigin, PackError> {
    match v {
        0 => Ok(FormOrigin::Generated),
        1 => Ok(FormOrigin::Overridden),
        2 => Ok(FormOrigin::Wiktionary),
        3 => Ok(FormOrigin::Curated),
        _ => Err(arch_err("invalid FormOrigin discriminant")),
    }
}
fn rel_to_u8(r: EtymologyRelation) -> u8 {
    match r {
        EtymologyRelation::Inherited => 0,
        EtymologyRelation::Derived => 1,
        EtymologyRelation::Borrowed => 2,
        EtymologyRelation::Cognate => 3,
        EtymologyRelation::Uncertain => 4,
    }
}
fn rel_from_u8(v: u8) -> Result<EtymologyRelation, PackError> {
    match v {
        0 => Ok(EtymologyRelation::Inherited),
        1 => Ok(EtymologyRelation::Derived),
        2 => Ok(EtymologyRelation::Borrowed),
        3 => Ok(EtymologyRelation::Cognate),
        4 => Ok(EtymologyRelation::Uncertain),
        _ => Err(arch_err("invalid EtymologyRelation discriminant")),
    }
}

/// Encodes a single `ENTRIES` record.
pub fn encode_entry_record(e: &V2EntryRecord) -> Result<Vec<u8>, PackError> {
    if e.affix.is_some() && e.pos != Pos::X {
        return Err(arch_err("affix is only valid when pos is Pos::X"));
    }
    if e.sources.is_empty() {
        return Err(arch_err("entry must have at least one source"));
    }
    let mut out = Vec::new();
    encode_varint_u32(e.id.0, &mut out);
    encode_varint_u32(e.lang.0, &mut out);
    encode_varint_u32(e.lemma.0, &mut out);
    out.push(pos_to_u8(e.pos));
    let flags = u8::from(e.affix.is_some())
        | (u8::from(e.gender.is_some()) << 1)
        | (u8::from(e.class.is_some()) << 2)
        | (u8::from(e.stems.is_some()) << 3)
        | (u8::from(e.name.is_some()) << 4);
    out.push(flags);
    if let Some(a) = e.affix {
        out.push(affix_to_u8(a));
    }
    if let Some(g) = &e.gender {
        out.push(gender_to_u8(g.value));
        encode_varint_u32(g.source.0, &mut out);
        encode_varint_u32(g.review.0, &mut out);
    }
    if let Some(c) = &e.class {
        encode_varint_u32(c.value.0, &mut out);
        encode_varint_u32(c.source.0, &mut out);
        encode_varint_u32(c.review.0, &mut out);
    }
    if let Some(st) = &e.stems {
        push_count(st.value.len(), &mut out)?;
        for s in &st.value {
            encode_varint_u32(s.0, &mut out);
        }
        encode_varint_u32(st.source.0, &mut out);
        encode_varint_u32(st.review.0, &mut out);
    }
    push_count(e.overrides.len(), &mut out)?;
    for ov in &e.overrides {
        out.push(override_to_u8(ov.kind) | (u8::from(ov.form.is_some()) << 2));
        encode_varint_u32(ov.slot.0, &mut out);
        if let Some(f) = ov.form {
            encode_varint_u32(f.0, &mut out);
        }
        encode_varint_u32(ov.source.0, &mut out);
        encode_varint_u32(ov.review.0, &mut out);
    }
    push_count(e.senses.len(), &mut out)?;
    for s in &e.senses {
        encode_varint_u32(s.id.0, &mut out);
        push_count(s.glosses.len(), &mut out)?;
        for g in &s.glosses {
            encode_varint_u32(g.lang.0, &mut out);
            encode_varint_u32(g.text.0, &mut out);
            encode_varint_u32(g.source.0, &mut out);
            encode_varint_u32(g.review.0, &mut out);
        }
        push_count(s.tags.len(), &mut out)?;
        for t in &s.tags {
            encode_varint_u32(t.0, &mut out);
        }
    }
    if let Some(n) = &e.name {
        let nf = u8::from(n.kind == NameKind::Element)
            | (u8::from(n.compounding_stem.is_some()) << 1)
            | (u8::from(n.gender.is_some()) << 2);
        out.push(nf);
        push_count(n.positions.len(), &mut out)?;
        for &p in &n.positions {
            out.push(position_to_u8(p));
        }
        if let Some(cs) = n.compounding_stem {
            encode_varint_u32(cs.0, &mut out);
        }
        if let Some(g) = n.gender {
            out.push(gender_to_u8(g));
        }
        push_count(n.sources.len(), &mut out)?;
        for s in &n.sources {
            encode_varint_u32(s.0, &mut out);
        }
        encode_varint_u32(n.review.0, &mut out);
    }
    push_count(e.wiktionary_forms.len(), &mut out)?;
    for wf in &e.wiktionary_forms {
        encode_varint_u32(wf.slot.0, &mut out);
        encode_varint_u32(wf.form.0, &mut out);
    }
    push_rune_keys(&e.rune_keys, &mut out)?;
    push_count(e.sources.len(), &mut out)?;
    for s in &e.sources {
        encode_varint_u32(s.0, &mut out);
    }
    encode_varint_u32(e.review.0, &mut out);
    Ok(out)
}

/// Decodes and validates a single `ENTRIES` record.
pub fn decode_entry_record(bytes: &[u8]) -> Result<V2EntryRecord, PackError> {
    let mut r = SliceReader::new(bytes);
    let id = r.sid()?;
    let lang = r.sid()?;
    let lemma = r.sid()?;
    let pos = pos_from_u8(r.u8()?)?;
    let flags = r.u8()?;
    if flags & 0xe0 != 0 {
        return Err(arch_err("reserved flag bits set in ENTRIES record"));
    }
    let affix = if flags & 0x01 != 0 {
        if pos != Pos::X {
            return Err(arch_err("affix is only valid when pos is Pos::X"));
        }
        Some(affix_from_u8(r.u8()?)?)
    } else {
        None
    };
    let gender = if flags & 0x02 != 0 {
        Some(V2Fact {
            value: gender_from_u8(r.u8()?)?,
            source: read_src_id(&mut r)?,
            review: read_rev_id(&mut r)?,
        })
    } else {
        None
    };
    let class = if flags & 0x04 != 0 {
        Some(V2Fact {
            value: r.sid()?,
            source: read_src_id(&mut r)?,
            review: read_rev_id(&mut r)?,
        })
    } else {
        None
    };
    let stems = if flags & 0x08 != 0 {
        let sc = r.vu32()?;
        let mut vals = cap_vec(sc, r.rem());
        for _ in 0..sc {
            vals.push(r.sid()?);
        }
        Some(V2Fact {
            value: vals,
            source: read_src_id(&mut r)?,
            review: read_rev_id(&mut r)?,
        })
    } else {
        None
    };
    let ov_count = r.vu32()?;
    let mut overrides = cap_vec(ov_count, r.rem() / 4);
    for _ in 0..ov_count {
        let kf = r.u8()?;
        if kf & 0xf8 != 0 {
            return Err(arch_err("reserved flag bits set in override record"));
        }
        overrides.push(V2FormOverride {
            kind: override_from_u8(kf & 0x03)?,
            slot: r.sid()?,
            form: r.opt_sid(kf & 0x04 != 0)?,
            source: read_src_id(&mut r)?,
            review: read_rev_id(&mut r)?,
        });
    }
    let sense_count = r.vu32()?;
    let mut senses = cap_vec(sense_count, r.rem() / 3);
    for _ in 0..sense_count {
        let sid = r.sid()?;
        let gc = r.vu32()?;
        let mut glosses = cap_vec(gc, r.rem() / 4);
        for _ in 0..gc {
            glosses.push(V2Gloss {
                lang: r.sid()?,
                text: r.sid()?,
                source: read_src_id(&mut r)?,
                review: read_rev_id(&mut r)?,
            });
        }
        let tc = r.vu32()?;
        let mut tags = cap_vec(tc, r.rem());
        for _ in 0..tc {
            tags.push(r.sid()?);
        }
        senses.push(V2Sense {
            id: sid,
            glosses,
            tags,
        });
    }
    let name = if flags & 0x10 != 0 {
        let nf = r.u8()?;
        if nf & 0xf8 != 0 {
            return Err(arch_err("reserved flag bits set in name metadata"));
        }
        let kind = if nf & 0x01 != 0 {
            NameKind::Element
        } else {
            NameKind::Name
        };
        let pc = r.vu32()?;
        let mut positions = cap_vec(pc, r.rem());
        for _ in 0..pc {
            positions.push(position_from_u8(r.u8()?)?);
        }
        let compounding_stem = r.opt_sid(nf & 0x02 != 0)?;
        let ngender = if nf & 0x04 != 0 {
            Some(gender_from_u8(r.u8()?)?)
        } else {
            None
        };
        let nsc = r.vu32()?;
        let mut nsources = cap_vec(nsc, r.rem());
        for _ in 0..nsc {
            nsources.push(read_src_id(&mut r)?);
        }
        Some(V2NameData {
            kind,
            positions,
            compounding_stem,
            gender: ngender,
            sources: nsources,
            review: read_rev_id(&mut r)?,
        })
    } else {
        None
    };
    let wfc = r.vu32()?;
    let mut wiktionary_forms = cap_vec(wfc, r.rem() / 2);
    for _ in 0..wfc {
        wiktionary_forms.push(V2WiktionaryForm {
            slot: r.sid()?,
            form: r.sid()?,
        });
    }
    let rune_keys = read_rune_keys(&mut r)?;
    let src_count = r.vu32()?;
    if src_count == 0 {
        return Err(arch_err("entry must have at least one source"));
    }
    let mut sources = cap_vec(src_count, r.rem());
    for _ in 0..src_count {
        sources.push(read_src_id(&mut r)?);
    }
    let review = read_rev_id(&mut r)?;
    r.finish()?;
    Ok(V2EntryRecord {
        id,
        lang,
        lemma,
        pos,
        affix,
        gender,
        class,
        stems,
        overrides,
        senses,
        name,
        wiktionary_forms,
        rune_keys,
        sources,
        review,
    })
}

/// Encodes a single `FORMS` record.
pub fn encode_forms_record(forms: &V2EntryForms) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    push_count(forms.rows.len(), &mut out)?;
    for row in &forms.rows {
        encode_varint_u32(row.slot.0, &mut out);
        encode_varint_u32(row.form.0, &mut out);
        out.push(origin_to_u8(row.origin));
        push_rune_keys(&row.rune_keys, &mut out)?;
    }
    Ok(out)
}

/// Decodes a single `FORMS` record.
pub fn decode_forms_record(bytes: &[u8]) -> Result<V2EntryForms, PackError> {
    let mut r = SliceReader::new(bytes);
    let count = r.vu32()?;
    let mut rows = cap_vec(count, r.rem() / 4);
    for _ in 0..count {
        rows.push(V2FormRow {
            slot: r.sid()?,
            form: r.sid()?,
            origin: origin_from_u8(r.u8()?)?,
            rune_keys: read_rune_keys(&mut r)?,
        });
    }
    r.finish()?;
    Ok(V2EntryForms { rows })
}

/// Encodes a single `ETYM_NODES` DAG node.
pub fn encode_etym_node(node: &V2DescendantNode) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    let flags = u8::from(node.uncertain)
        | (u8::from(node.target_id.is_some()) << 1)
        | (u8::from(node.own_source.is_some()) << 2);
    out.push(flags);
    encode_varint_u32(node.lang.0, &mut out);
    encode_varint_u32(node.term.0, &mut out);
    if let Some(tid) = node.target_id {
        encode_varint_u32(tid.0, &mut out);
    }
    if let Some(src) = node.own_source {
        encode_varint_u32(src.0, &mut out);
    }
    encode_varint_u32(node.review.0, &mut out);
    push_count(node.children.len(), &mut out)?;
    for c in &node.children {
        encode_varint_u32(c.0, &mut out);
    }
    Ok(out)
}

/// Decodes a single `ETYM_NODES` node, enforcing `child < node_id` to prevent cycles.
pub fn decode_etym_node(bytes: &[u8], node_id: u32) -> Result<V2DescendantNode, PackError> {
    let mut r = SliceReader::new(bytes);
    let flags = r.u8()?;
    if flags & 0xf8 != 0 {
        return Err(arch_err("reserved flag bits set in ETYM_NODES record"));
    }
    let uncertain = flags & 0x01 != 0;
    let lang = r.sid()?;
    let term = r.sid()?;
    let target_id = r.opt_sid(flags & 0x02 != 0)?;
    let own_source = if flags & 0x04 != 0 {
        Some(read_src_id(&mut r)?)
    } else {
        None
    };
    let review = read_rev_id(&mut r)?;
    let cc = r.vu32()?;
    let mut children = cap_vec(cc, r.rem());
    for _ in 0..cc {
        let cid = r.vu32()?;
        if cid >= node_id {
            return Err(arch_err(
                "ETYM_NODES child ID must be strictly less than parent ID",
            ));
        }
        children.push(EtymNodeId(cid));
    }
    r.finish()?;
    Ok(V2DescendantNode {
        lang,
        term,
        target_id,
        uncertain,
        own_source,
        review,
        children,
    })
}

/// Encodes a single `ETYM` record.
pub fn encode_etym_record(etym: &V2EntryEtymology) -> Result<Vec<u8>, PackError> {
    let mut out = Vec::new();
    out.push(u8::from(etym.text.is_some()));
    if let Some(t) = etym.text {
        encode_varint_u32(t.0, &mut out);
    }
    push_count(etym.links.len(), &mut out)?;
    for l in &etym.links {
        let lf = rel_to_u8(l.relation)
            | (u8::from(l.term.is_some()) << 3)
            | (u8::from(l.gloss.is_some()) << 4)
            | (u8::from(l.target_id.is_some()) << 5);
        out.push(lf);
        encode_varint_u32(l.lang.0, &mut out);
        if let Some(v) = l.term {
            encode_varint_u32(v.0, &mut out);
        }
        if let Some(v) = l.gloss {
            encode_varint_u32(v.0, &mut out);
        }
        if let Some(v) = l.target_id {
            encode_varint_u32(v.0, &mut out);
        }
        encode_varint_u32(l.source.0, &mut out);
        encode_varint_u32(l.review.0, &mut out);
    }
    push_count(etym.root_nodes.len(), &mut out)?;
    for nid in &etym.root_nodes {
        encode_varint_u32(nid.0, &mut out);
    }
    Ok(out)
}

/// Decodes a single `ETYM` record.
pub fn decode_etym_record(bytes: &[u8]) -> Result<V2EntryEtymology, PackError> {
    let mut r = SliceReader::new(bytes);
    let flags = r.u8()?;
    if flags & 0xfe != 0 {
        return Err(arch_err("reserved flag bits set in ETYM record"));
    }
    let text = r.opt_sid(flags & 0x01 != 0)?;
    let lc = r.vu32()?;
    let mut links = cap_vec(lc, r.rem() / 4);
    for _ in 0..lc {
        let lf = r.u8()?;
        if lf & 0xc0 != 0 {
            return Err(arch_err("reserved flag bits set in etymology link"));
        }
        links.push(V2EtymologyLink {
            relation: rel_from_u8(lf & 0x07)?,
            lang: r.sid()?,
            term: r.opt_sid(lf & 0x08 != 0)?,
            gloss: r.opt_sid(lf & 0x10 != 0)?,
            target_id: r.opt_sid(lf & 0x20 != 0)?,
            source: read_src_id(&mut r)?,
            review: read_rev_id(&mut r)?,
        });
    }
    let rc = r.vu32()?;
    let mut root_nodes = cap_vec(rc, r.rem());
    for _ in 0..rc {
        root_nodes.push(EtymNodeId(r.vu32()?));
    }
    r.finish()?;
    Ok(V2EntryEtymology {
        text,
        links,
        root_nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_entry() -> V2EntryRecord {
        V2EntryRecord {
            id: StringId(0),
            lang: StringId(1),
            lemma: StringId(2),
            pos: Pos::Noun,
            affix: None,
            gender: None,
            class: None,
            stems: None,
            overrides: Vec::new(),
            senses: Vec::new(),
            name: None,
            wiktionary_forms: Vec::new(),
            rune_keys: Vec::new(),
            sources: vec![SourceId(0)],
            review: ReviewId(0),
        }
    }

    fn full_entry() -> V2EntryRecord {
        let rk = RuneKeyRef {
            prefix: StringId(10),
            body: StringId(11),
        };
        V2EntryRecord {
            id: StringId(0),
            lang: StringId(1),
            lemma: StringId(2),
            pos: Pos::X,
            affix: Some(AffixKind::Suffix),
            gender: Some(V2Fact {
                value: Gender::Neut,
                source: SourceId(0),
                review: ReviewId(0),
            }),
            class: Some(V2Fact {
                value: StringId(3),
                source: SourceId(0),
                review: ReviewId(1),
            }),
            stems: Some(V2Fact {
                value: vec![StringId(4), StringId(5)],
                source: SourceId(0),
                review: ReviewId(0),
            }),
            overrides: vec![V2FormOverride {
                kind: OverrideKind::Defective,
                slot: StringId(6),
                form: None,
                source: SourceId(0),
                review: ReviewId(0),
            }],
            senses: vec![V2Sense {
                id: StringId(7),
                glosses: vec![V2Gloss {
                    lang: StringId(1),
                    text: StringId(8),
                    source: SourceId(0),
                    review: ReviewId(0),
                }],
                tags: vec![StringId(9)],
            }],
            name: Some(V2NameData {
                kind: NameKind::Element,
                positions: vec![Position::First, Position::Second],
                compounding_stem: Some(StringId(12)),
                gender: Some(Gender::Masc),
                sources: vec![SourceId(0)],
                review: ReviewId(1),
            }),
            wiktionary_forms: vec![V2WiktionaryForm {
                slot: StringId(6),
                form: StringId(2),
            }],
            rune_keys: vec![rk],
            sources: vec![SourceId(0), SourceId(1)],
            review: ReviewId(0),
        }
    }

    #[test]
    fn entry_round_trips_and_rejects_invalid() {
        for e in [minimal_entry(), full_entry()] {
            let b = encode_entry_record(&e).unwrap();
            assert_eq!(decode_entry_record(&b).unwrap(), e);
            assert!(matches!(
                decode_entry_record(&b[..b.len() - 1]),
                Err(PackError::Archive(_))
            ));
            let mut tr = b;
            tr.push(0);
            assert!(matches!(
                decode_entry_record(&tr),
                Err(PackError::Archive(_))
            ));
        }

        // Affix on non-Pos::X rejected on encode and decode.
        let mut bad_affix = full_entry();
        bad_affix.pos = Pos::Noun;
        assert!(matches!(
            encode_entry_record(&bad_affix),
            Err(PackError::Archive(_))
        ));
        let mut raw_affix = encode_entry_record(&minimal_entry()).unwrap();
        raw_affix[4] = 0x01; // has_affix on Pos::Noun
        raw_affix.insert(5, 0);
        assert!(matches!(
            decode_entry_record(&raw_affix),
            Err(PackError::Archive(_))
        ));

        // Reserved flags (every bit), invalid Pos, empty sources, overlong varint.
        let min_bytes = encode_entry_record(&minimal_entry()).unwrap();
        for bit in 5..8 {
            let mut bad_flags = min_bytes.clone();
            bad_flags[4] |= 1 << bit;
            assert!(matches!(
                decode_entry_record(&bad_flags),
                Err(PackError::Archive(_))
            ));
        }
        let mut bad_pos = min_bytes.clone();
        bad_pos[3] = 13;
        assert!(matches!(
            decode_entry_record(&bad_pos),
            Err(PackError::Archive(_))
        ));

        // Out-of-range affix (2) and gender (3) in whole ENTRIES records.
        let mut with_affix = minimal_entry();
        with_affix.pos = Pos::X;
        with_affix.affix = Some(AffixKind::Prefix);
        let mut bad_affix_val = encode_entry_record(&with_affix).unwrap();
        assert_eq!(bad_affix_val[5], 0);
        bad_affix_val[5] = 2;
        assert!(matches!(
            decode_entry_record(&bad_affix_val),
            Err(PackError::Archive(_))
        ));

        let mut with_gender = minimal_entry();
        with_gender.gender = Some(V2Fact {
            value: Gender::Masc,
            source: SourceId(0),
            review: ReviewId(0),
        });
        let mut bad_gender_val = encode_entry_record(&with_gender).unwrap();
        assert_eq!(bad_gender_val[5], 0);
        bad_gender_val[5] = 3;
        assert!(matches!(
            decode_entry_record(&bad_gender_val),
            Err(PackError::Archive(_))
        ));

        // Every reserved bit in override kind_and_flags (bits 3..=7).
        let mut with_override = minimal_entry();
        with_override.overrides.push(V2FormOverride {
            kind: OverrideKind::Defective,
            slot: StringId(6),
            form: None,
            source: SourceId(0),
            review: ReviewId(0),
        });
        let ov_bytes = encode_entry_record(&with_override).unwrap();
        assert_eq!(ov_bytes[6], override_to_u8(OverrideKind::Defective));
        for bit in 3..8 {
            let mut bad_ov = ov_bytes.clone();
            bad_ov[6] |= 1 << bit;
            assert!(matches!(
                decode_entry_record(&bad_ov),
                Err(PackError::Archive(_))
            ));
        }

        // Every reserved bit in name_flags (bits 3..=7).
        let mut with_name = minimal_entry();
        with_name.name = Some(V2NameData {
            kind: NameKind::Element,
            positions: vec![Position::First],
            compounding_stem: None,
            gender: Some(Gender::Masc),
            sources: vec![SourceId(0)],
            review: ReviewId(0),
        });
        let name_bytes = encode_entry_record(&with_name).unwrap();
        assert_eq!(name_bytes[7], 0x05);
        for bit in 3..8 {
            let mut bad_nf = name_bytes.clone();
            bad_nf[7] |= 1 << bit;
            assert!(matches!(
                decode_entry_record(&bad_nf),
                Err(PackError::Archive(_))
            ));
        }

        let mut empty_src = minimal_entry();
        empty_src.sources.clear();
        assert!(matches!(
            encode_entry_record(&empty_src),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_entry_record(&[0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_entry_record(&[0x81, 0x00, 1, 2, 0, 0, 0, 0, 0, 0, 1, 0, 0]),
            Err(PackError::Archive(_))
        ));
    }

    #[test]
    fn forms_etym_node_and_etym_round_trip_and_reject_invalid() {
        let rk = RuneKeyRef {
            prefix: StringId(1),
            body: StringId(2),
        };
        for forms in [
            V2EntryForms { rows: Vec::new() },
            V2EntryForms {
                rows: vec![
                    V2FormRow {
                        slot: StringId(1),
                        form: StringId(2),
                        origin: FormOrigin::Generated,
                        rune_keys: vec![rk],
                    },
                    V2FormRow {
                        slot: StringId(3),
                        form: StringId(4),
                        origin: FormOrigin::Curated,
                        rune_keys: Vec::new(),
                    },
                ],
            },
        ] {
            let b = encode_forms_record(&forms).unwrap();
            assert_eq!(decode_forms_record(&b).unwrap(), forms);
            let mut tr = b;
            tr.push(0);
            assert!(matches!(
                decode_forms_record(&tr),
                Err(PackError::Archive(_))
            ));
        }
        assert!(matches!(
            decode_forms_record(&[1, 1, 2, 4, 0]),
            Err(PackError::Archive(_))
        ));

        let node_min = V2DescendantNode {
            lang: StringId(1),
            term: StringId(2),
            target_id: None,
            uncertain: false,
            own_source: None,
            review: ReviewId(0),
            children: Vec::new(),
        };
        let node_full = V2DescendantNode {
            lang: StringId(1),
            term: StringId(2),
            target_id: Some(StringId(3)),
            uncertain: true,
            own_source: Some(SourceId(0)),
            review: ReviewId(0),
            children: vec![EtymNodeId(0), EtymNodeId(1)],
        };
        assert_eq!(
            decode_etym_node(&encode_etym_node(&node_min).unwrap(), 0).unwrap(),
            node_min
        );
        let nb = encode_etym_node(&node_full).unwrap();
        assert_eq!(decode_etym_node(&nb, 2).unwrap(), node_full);
        // Self-cycle (child == node_id) and forward edge (child > node_id).
        assert!(matches!(
            decode_etym_node(&nb, 1),
            Err(PackError::Archive(_))
        ));
        assert!(matches!(
            decode_etym_node(&nb, 0),
            Err(PackError::Archive(_))
        ));
        for bit in 3..8 {
            let mut bad_nf = nb.clone();
            bad_nf[0] |= 1 << bit;
            assert!(matches!(
                decode_etym_node(&bad_nf, 2),
                Err(PackError::Archive(_))
            ));
        }
        let mut tr_n = nb;
        tr_n.push(0);
        assert!(matches!(
            decode_etym_node(&tr_n, 2),
            Err(PackError::Archive(_))
        ));

        for etym in [
            V2EntryEtymology {
                text: None,
                links: Vec::new(),
                root_nodes: Vec::new(),
            },
            V2EntryEtymology {
                text: Some(StringId(1)),
                links: vec![V2EtymologyLink {
                    relation: EtymologyRelation::Uncertain,
                    lang: StringId(2),
                    term: Some(StringId(3)),
                    gloss: Some(StringId(4)),
                    target_id: Some(StringId(5)),
                    source: SourceId(0),
                    review: ReviewId(0),
                }],
                root_nodes: vec![EtymNodeId(2)],
            },
        ] {
            let eb = encode_etym_record(&etym).unwrap();
            assert_eq!(decode_etym_record(&eb).unwrap(), etym);
            let mut tr = eb;
            tr.push(0);
            assert!(matches!(
                decode_etym_record(&tr),
                Err(PackError::Archive(_))
            ));
        }
        for bit in 1..8 {
            assert!(matches!(
                decode_etym_record(&[1 << bit, 0, 0]),
                Err(PackError::Archive(_))
            ));
        }
        let one_link = V2EntryEtymology {
            text: None,
            links: vec![V2EtymologyLink {
                relation: EtymologyRelation::Inherited,
                lang: StringId(2),
                term: None,
                gloss: None,
                target_id: None,
                source: SourceId(0),
                review: ReviewId(0),
            }],
            root_nodes: Vec::new(),
        };
        let link_bytes = encode_etym_record(&one_link).unwrap();
        assert_eq!(link_bytes[2], rel_to_u8(EtymologyRelation::Inherited));
        for bit in 6..8 {
            let mut bad_lf = link_bytes.clone();
            bad_lf[2] |= 1 << bit;
            assert!(matches!(
                decode_etym_record(&bad_lf),
                Err(PackError::Archive(_))
            ));
        }
        assert!(matches!(
            decode_etym_record(&[0, 1, 5, 0, 0, 0, 0]),
            Err(PackError::Archive(_))
        ));
    }

    #[test]
    fn enum_helpers_cover_all_variants() {
        for p in [
            Pos::Noun,
            Pos::Propn,
            Pos::Verb,
            Pos::Adj,
            Pos::Adv,
            Pos::Pron,
            Pos::Det,
            Pos::Num,
            Pos::Adp,
            Pos::Cconj,
            Pos::Part,
            Pos::Intj,
            Pos::X,
        ] {
            assert_eq!(pos_from_u8(pos_to_u8(p)).unwrap(), p);
        }
        for a in [AffixKind::Prefix, AffixKind::Suffix] {
            assert_eq!(affix_from_u8(affix_to_u8(a)).unwrap(), a);
        }
        assert!(affix_from_u8(2).is_err());
        for g in [Gender::Masc, Gender::Fem, Gender::Neut] {
            assert_eq!(gender_from_u8(gender_to_u8(g)).unwrap(), g);
        }
        assert!(gender_from_u8(3).is_err());
        for k in [
            OverrideKind::Form,
            OverrideKind::Addition,
            OverrideKind::Defective,
            OverrideKind::FullTable,
        ] {
            assert_eq!(override_from_u8(override_to_u8(k)).unwrap(), k);
        }
        for p in [Position::First, Position::Second] {
            assert_eq!(position_from_u8(position_to_u8(p)).unwrap(), p);
        }
        assert!(position_from_u8(2).is_err());
        for o in [
            FormOrigin::Generated,
            FormOrigin::Overridden,
            FormOrigin::Wiktionary,
            FormOrigin::Curated,
        ] {
            assert_eq!(origin_from_u8(origin_to_u8(o)).unwrap(), o);
        }
        for r in [
            EtymologyRelation::Inherited,
            EtymologyRelation::Derived,
            EtymologyRelation::Borrowed,
            EtymologyRelation::Cognate,
            EtymologyRelation::Uncertain,
        ] {
            assert_eq!(rel_from_u8(rel_to_u8(r)).unwrap(), r);
        }
    }
}
