//! Read-only, bounded ELF32 parser for the project's little-endian ARM executables.
//!
//! Keep raw ordering and duplicate entries. A symbol map alone would hide conflicts
//! and lose repeated ARM mapping symbols. See the [ELF specification](https://gabi.xinuos.com/elf/).
use alloc::collections::BTreeMap;
use std::path::Path;

use super::{bounded, extent, unique, word};

/// Maximum file size in bytes, inclusive of symbol and debugging tables.
const ELF_LIMIT: usize = 32 * 1024 * 1024;
/// File-backed program text, data or other content with no section-specific format.
pub(super) const PROGBITS: u32 = 1;
/// Section whose contents are allocated by the loader and have no file backing.
const NOBITS: u32 = 8;
/// Loadable program segment, including zero-initialized memory beyond the file bytes.
pub(super) const LOAD: u32 = 1;

/// Single ELF32 section in original order. Addresses and offsets are byte units.
#[derive(Clone, Debug)]
pub(crate) struct Section {
    /// ASCII name resolved against the section-name string table.
    pub name: String,
    /// Zero-based row number, including the null section.
    pub index: usize,
    /// ELF section type.
    pub kind: u32,
    /// ELF section flags, including write, allocated and executable bits.
    pub flags: u32,
    /// Start address in the target virtual map.
    pub address: u32,
    /// File offset, advisory for sections without stored bytes.
    pub offset: u32,
    /// Extent in bytes, including memory-only sections.
    pub size: u32,
    /// Associated section index, selecting the string table for a symbol table.
    pub link: u32,
    /// Record width in bytes, 16 for a static symbol table.
    pub entry_size: u32,
}

/// Program header. The initialized prefix can execute at a different address from its flash copy.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Segment {
    /// Program header type.
    pub kind: u32,
    /// File offset of the initialized prefix in bytes.
    pub offset: u32,
    /// Byte address after the startup copy.
    pub virtual_address: u32,
    /// Physical byte address of the file-backed prefix.
    pub physical: u32,
    /// Stored byte count.
    pub file_size: u32,
    /// Runtime byte count, including zero fill.
    pub memory_size: u32,
    /// ELF program flags selecting read, write and execute permissions.
    pub flags: u32,
    /// Load alignment in bytes. Zero and one both mean no constraint.
    pub alignment: u32,
}

/// Static symbol, including zero-sized declarations and repeated local names.
#[derive(Clone, Debug)]
pub(crate) struct Symbol {
    /// Bounded ASCII name.
    pub name: String,
    /// Raw symbol value, retaining the Thumb bit on functions.
    pub value: u32,
    /// Body or object size in bytes, zero for unsized entries.
    pub size: u32,
    /// Binding and type byte, with type in the lower four bits.
    pub info: u8,
    /// Section index, or the absolute or common symbol sentinel.
    pub index: usize,
}

/// One owned snapshot. All byte queries use this data without reopening the input.
#[derive(Clone, Debug)]
pub(crate) struct Elf {
    /// Complete original bytes, up to 32 MiB.
    pub data: Vec<u8>,
    /// All section headers, at most 4096.
    pub sections: Vec<Section>,
    /// All program headers, at most 1024.
    pub segments: Vec<Segment>,
    /// All static symbols from all tables, at most 262144.
    pub symbols: Vec<Symbol>,
}

impl Elf {
    /// Read and parse one bounded ELF at `path`.
    /// Return an owned snapshot with decoded headers and symbols.
    ///
    /// The SRAM helpers must have one matching flash copy and complete file backing. See
    /// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
    ///
    /// # Errors
    /// Propagate file errors and malformed input.
    pub(crate) fn read(path: &Path) -> Result<Self, String> { Self::parse(bounded(path, ELF_LIMIT, "ELF")?) }

    /// Take ownership of `data` and return a validated ARM snapshot.
    ///
    /// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
    /// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
    ///
    /// # Errors
    /// Reject malformed
    /// extents, unsupported headers, oversized tables, strings and conflicting functions.
    pub(crate) fn parse(data: Vec<u8>) -> Result<Self, String> {
        if data.len() > ELF_LIMIT {
            return Err("ELF byte bound".into());
        }
        let header = data.first_chunk::<52>().ok_or("truncated ELF header")?;
        if !header.starts_with(b"\x7fELF\x01\x01\x01") {
            return Err("expected ELF32 little endian".into());
        }
        if half(header, 16)? != 2 || half(header, 18)? != 40 || word(header, 20)? != 1 {
            return Err("expected executable ARM ELF version 1".into());
        }
        if half(header, 40)? != 52 {
            return Err("unexpected ELF header size".into());
        }
        let sections = read_sections(&data)?;
        let symbols = read_symbols(&data, &sections)?;
        let segments = read_segments(&data)?;
        Ok(Self {
            data,
            sections,
            segments,
            symbols,
        })
    }

    /// Resolve exactly one section by `name`.
    /// Return the matching section including its raw table index.
    ///
    /// The SRAM helpers must have one matching flash copy and complete file backing. See
    /// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
    ///
    /// # Errors
    /// Reject missing or duplicate rows.
    pub(crate) fn section(
        &self,
        name: &str,
    ) -> Result<&Section, String> {
        unique(self.sections.iter().filter(|section| section.name == name))
            .ok_or_else(|| format!("{name} requires exactly one section"))
    }

    /// Resolve exactly one symbol by `name`, including non-functions and declarations.
    /// Return the matching symbol with the original Thumb bit intact.
    ///
    /// Repeated local mapping names cannot mask an ambiguous executable function. See
    /// [`elf_symbol_collisions_and_mapping_symbols`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
    ///
    /// # Errors
    /// Missing and ambiguous names both fail.
    pub(crate) fn symbol(
        &self,
        name: &str,
    ) -> Result<&Symbol, String> {
        unique(self.symbols.iter().filter(|symbol| symbol.name == name))
            .ok_or_else(|| format!("requires exactly one symbol {name}"))
    }

    /// Iterate over sized function definitions in ELF order, retaining the raw Thumb bit.
    /// Return an iterator that preserves the ELF row order.
    ///
    /// Repeated local mapping names cannot mask an ambiguous executable function. See
    /// [`elf_symbol_collisions_and_mapping_symbols`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
    pub(crate) fn functions(&self) -> impl Iterator<Item = &Symbol> {
        self.symbols
            .iter()
            .filter(|symbol| symbol.info & 15 == 2 && symbol.size > 0)
    }

    /// Resolve exactly one sized function by `name`.
    /// Return the unique nonempty function definition.
    ///
    /// Repeated local mapping names cannot mask an ambiguous executable function. See
    /// [`elf_symbol_collisions_and_mapping_symbols`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
    ///
    /// # Errors
    /// Reject absent or ambiguous functions without exposing the input name.
    pub(crate) fn function(
        &self,
        name: &str,
    ) -> Result<&Symbol, String> {
        unique(self.functions().filter(|symbol| symbol.name == name))
            .ok_or_else(|| "missing or ambiguous ELF function".into())
    }

    /// Borrow the entire section named `name`.
    /// Return a slice with the exact file-backed extent.
    ///
    /// The SRAM helpers must have one matching flash copy and complete file backing. See
    /// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
    ///
    /// # Errors
    /// Reject absent, duplicate or unbacked bytes.
    pub(crate) fn section_bytes(
        &self,
        name: &str,
    ) -> Result<&[u8], String> {
        let section = self.section(name)?;
        if section.kind == NOBITS {
            return Err(format!("{name} is not file backed"));
        }
        extent(&self.data, section.offset, section.size)
    }

    /// Borrow the sized function named `name`, clearing the Thumb bit only for byte access.
    /// Return bytes from the defining section only.
    ///
    /// The SRAM helpers must have one matching flash copy and complete file backing. See
    /// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
    ///
    /// # Errors
    /// Reject missing definitions and extents outside their owning file-backed sections.
    pub(crate) fn function_bytes(
        &self,
        name: &str,
    ) -> Result<&[u8], String> {
        let symbol = self.function(name)?;
        let section = self.sections.get(symbol.index).ok_or("ELF function section")?;
        let relative = (symbol.value & !1)
            .checked_sub(section.address)
            .ok_or("ELF function start")?;
        if section.kind == NOBITS || relative.checked_add(symbol.size).is_none_or(|end| end > section.size) {
            return Err("ELF function exceeds file-backed section".into());
        }
        let offset = section.offset.checked_add(relative).ok_or("ELF function offset")?;
        extent(&self.data, offset, symbol.size)
    }

    /// Return the physical byte address of the first `size` bytes of `section`.
    ///
    /// The SRAM helpers must have one matching flash copy and complete file backing. See
    /// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
    ///
    /// # Errors
    /// Require one complete initialized LOAD, matching both virtual and file offsets.
    pub(crate) fn physical(
        &self,
        section: &Section,
        size: u32,
    ) -> Result<u32, String> {
        if size == 0 || size > section.size || section.kind == NOBITS {
            return Err(format!("{} is not file backed", section.name));
        }
        let candidates = self.segments.iter().filter_map(|segment| {
            let delta = section.address.checked_sub(segment.virtual_address)?;
            if segment.kind != LOAD
                || segment.offset.checked_add(delta)? != section.offset
                || delta.checked_add(size)? > segment.file_size
            {
                return None;
            }
            Some((segment, delta))
        });
        let (segment, delta) =
            unique(candidates).ok_or_else(|| format!("{} requires exactly one load mapping", section.name))?;
        segment.validate(&self.data)?;
        segment
            .physical
            .checked_add(delta)
            .ok_or_else(|| "ELF physical address overflow".into())
    }
}

/// Decode one little-endian halfword at byte `offset` in `data`.
/// Return the complete 16-bit value.
///
/// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject truncated halfwords.
fn half(
    data: &[u8],
    offset: usize,
) -> Result<u16, String> {
    let pair = data
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .ok_or("truncated ELF halfword")?;
    Ok(u16::from_le_bytes(*pair))
}

/// Read the ASCII name at byte `offset` in `strings`.
/// Return an owned name excluding the terminator.
///
/// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject invalid offsets, non-ASCII names or a missing terminator within 4097 bytes.
fn read_name(
    strings: &[u8],
    offset: u32,
) -> Result<String, String> {
    let start = usize::try_from(offset).map_err(|error| error.to_string())?;
    let tail = strings.get(start..).ok_or("ELF string offset")?;
    let end = tail
        .iter()
        .take(4097)
        .position(|&byte| byte == 0)
        .ok_or("ELF string terminator or name bound")?;
    let bytes = tail
        .get(..end)
        .filter(|bytes| bytes.is_ascii())
        .ok_or("non-ASCII ELF name")?;
    String::from_utf8(bytes.to_vec()).map_err(|error| error.to_string())
}

/// Return the complete string table bytes of `section` in `data`.
///
/// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject another section type or a truncated table.
fn strings<'image>(
    data: &'image [u8],
    section: &Section,
) -> Result<&'image [u8], String> {
    if section.kind != 3 {
        return Err("ELF string table type".into());
    }
    extent(data, section.offset, section.size)
}

/// Read all section headers from ELF `data`.
/// Return headers in original index order, including the null section.
///
/// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject invalid table geometry, names or file-backed extents.
fn read_sections(data: &[u8]) -> Result<Vec<Section>, String> {
    let count = u32::from(half(data, 48)?);
    let name_index = usize::from(half(data, 50)?);
    if half(data, 46)? != 40 || !(1..=4096).contains(&count) {
        return Err("ELF section count or width".into());
    }
    let table = extent(data, word(data, 32)?, count.checked_mul(40).ok_or("ELF section bound")?)?;
    let mut sections = Vec::new();
    for (index, row) in table.as_chunks::<40>().0.iter().enumerate() {
        let section = Section {
            name: String::new(),
            index,
            kind: word(row, 4)?,
            flags: word(row, 8)?,
            address: word(row, 12)?,
            offset: word(row, 16)?,
            size: word(row, 20)?,
            link: word(row, 24)?,
            entry_size: word(row, 36)?,
        };
        if section.kind != NOBITS {
            let _bytes = extent(data, section.offset, section.size)?;
        }
        if section.flags & 2 != 0 && section.address.checked_add(section.size).is_none() {
            return Err("ELF allocated section overflows address space".into());
        }
        sections.push(section);
    }
    let names = strings(data, sections.get(name_index).ok_or("ELF section name table index")?)?;
    for (section, row) in sections.iter_mut().zip(table.as_chunks::<40>().0.iter()) {
        section.name = read_name(names, word(row, 0)?)?;
    }
    Ok(sections)
}

/// Read and validate all static symbol tables in `data` using indexed `sections`.
/// Return raw symbols in table order, retaining distinct local mapping entries.
///
/// Repeated local mapping names cannot mask an ambiguous executable function. See
/// [`elf_symbol_collisions_and_mapping_symbols`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject bad string tables, oversized or malformed rows and ambiguous function names.
fn read_symbols(
    data: &[u8],
    sections: &[Section],
) -> Result<Vec<Symbol>, String> {
    let mut symbols = Vec::new();
    let mut remaining = 16_usize * 1024 * 1024;
    for section in sections.iter().filter(|section| section.kind == 2) {
        if section.entry_size != 16 || !section.size.is_multiple_of(16) {
            return Err("unexpected ELF symbol size".into());
        }
        let index = usize::try_from(section.link).map_err(|error| error.to_string())?;
        let names = strings(data, sections.get(index).ok_or("ELF symbol string table index")?)?;
        let rows = extent(data, section.offset, section.size)?.as_chunks::<16>().0.iter();
        if symbols
            .len()
            .checked_add(rows.len())
            .is_none_or(|total| total > 0x0004_0000)
        {
            return Err("ELF symbol bound".into());
        }
        for row in rows {
            let symbol = Symbol {
                name: read_name(names, word(row, 0)?)?,
                value: word(row, 4)?,
                size: word(row, 8)?,
                info: *row.get(12).ok_or("ELF symbol type")?,
                index: usize::from(half(row, 14)?),
            };
            remaining = remaining
                .checked_sub(symbol.name.len())
                .ok_or("ELF aggregate name bound")?;
            if symbol.index >= sections.len() && !matches!(symbol.index, 0xFFF1 | 0xFFF2) {
                return Err("ELF symbol section index".into());
            }
            let prefix = symbol.name.split('.').next();
            if matches!(prefix, Some("$t" | "$d" | "$a")) && (symbol.info != 0 || symbol.size != 0) {
                return Err("mapping symbol must be local NOTYPE with zero size".into());
            }
            symbols.push(symbol);
        }
    }
    let mut names = BTreeMap::new();
    for symbol in &symbols {
        let function = symbol.info & 15 == 2;
        if names
            .insert(symbol.name.as_str(), function)
            .is_some_and(|earlier| earlier || function)
        {
            return Err("ambiguous ELF function".into());
        }
    }
    Ok(symbols)
}

impl Segment {
    /// Check file bounds in `data` and validate LOAD geometry.
    /// Return success if every referenced extent is representable and present.
    ///
    /// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
    /// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
    ///
    /// # Errors
    /// Reject truncation, 32-bit address overflow, excessive file size, invalid
    /// alignment and file-to-virtual incongruence.
    pub(super) fn validate(
        &self,
        data: &[u8],
    ) -> Result<(), String> {
        if self.file_size > 0 {
            let _bytes = extent(data, self.offset, self.file_size)?;
        }
        if self.kind == LOAD {
            if self.file_size > self.memory_size {
                return Err("ELF load file size exceeds memory size".into());
            }
            if self.physical.checked_add(self.file_size).is_none()
                || self.virtual_address.checked_add(self.memory_size).is_none()
            {
                return Err("ELF load address overflow".into());
            }
            if self.alignment > 1 {
                let mask = self.alignment.checked_sub(1).ok_or("ELF load alignment")?;
                if !self.alignment.is_power_of_two() || self.offset & mask != self.virtual_address & mask {
                    return Err("ELF load alignment or congruence".into());
                }
            }
        }
        Ok(())
    }
}

/// Read all program headers from ELF `data`.
/// Return the validated segments in table order.
///
/// Truncated tables, impossible segment sizes and unterminated strings must reject the input. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject malformed tables and load mappings.
fn read_segments(data: &[u8]) -> Result<Vec<Segment>, String> {
    let count = u32::from(half(data, 44)?);
    if half(data, 42)? != 32 || !(1..=1024).contains(&count) {
        return Err("ELF program header count or width".into());
    }
    let table = extent(
        data,
        word(data, 28)?,
        count.checked_mul(32).ok_or("ELF program-header bound")?,
    )?;
    table
        .as_chunks::<32>()
        .0
        .iter()
        .map(|row| {
            let segment = Segment {
                kind: word(row, 0)?,
                offset: word(row, 4)?,
                virtual_address: word(row, 8)?,
                physical: word(row, 12)?,
                file_size: word(row, 16)?,
                memory_size: word(row, 20)?,
                flags: word(row, 24)?,
                alignment: word(row, 28)?,
            };
            segment.validate(data)?;
            Ok(segment)
        })
        .collect()
}
