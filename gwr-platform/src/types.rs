// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

use std::collections::BTreeMap;

use byte_unit::Byte;
use clap::ValueEnum;
use gwr_models::fabric::FabricPortSelection;
use gwr_models::fabric::node::FabricRoutingAlgorithm;
use gwr_models::processing_element::compute::{ComputeConfig, OperationClass};
use serde::de::{Deserializer, Error};
use serde::{Deserialize, Serialize};
use yaml_serde::Value;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformConfig {
    pub clocks: Vec<ClockSection>,
    pub default_clock: String,
    /// Named operation classes shared by processing-element capabilities.
    #[serde(default)]
    pub operation_classes: BTreeMap<String, OperationClass>,
    pub memory_maps: Vec<MemoryMapSection>,
    /// Named virtual address spaces referenced by processing elements.
    #[serde(default)]
    pub address_spaces: Vec<AddressSpaceSection>,
    pub defaults: Option<DefaultsSection>,
    pub processing_elements: Option<Vec<ProcessingElementSection>>,
    pub caches: Option<Vec<CacheSection>>,
    pub coherency_managers: Option<Vec<CoherencyManagerSection>>,
    pub fabrics: Option<Vec<FabricSection>>,
    pub memories: Option<Vec<MemorySection>>,
    pub connections: Option<Vec<ConnectSection>>,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClockSection {
    pub name: String,
    pub frequency_mhz: f64,
}

#[derive(Debug, Deserialize)]
pub struct DefaultsSection {
    pub pe_config: Option<ProcessingElementConfigSection>,
    pub cache_config: Option<CacheConfigSection>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct MemoryMapSection {
    pub name: String,
    /// Names of memories included in this map.
    pub devices: Vec<String>,
}

/// An explicit mapping policy for memories in a named address space.
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields, tag = "policy", rename_all = "lowercase")]
pub enum AddressRegionSection {
    /// Consecutive `access_bytes` chunks rotate over the listed banks.
    Striped {
        /// Nonempty list of equal-capacity memories from the selected memory
        /// map. Banks must be physically contiguous in increasing address
        /// order. The virtual base is the first bank's physical base; the
        /// virtual capacity is the sum of the bank capacities.
        devices: Vec<String>,
    },
}

/// A named PE virtual address space backed by a physical memory map.
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AddressSpaceSection {
    /// Name referenced by [`ProcessingElementSection::address_space`].
    pub name: String,
    /// Name of the physical memory map supplying this address space's memories.
    pub memory_map: String,
    /// PE memory access granularity and stripe width in bytes.
    /// Defaults to 32 and must be positive.
    pub access_bytes: Option<usize>,
    /// Explicit mapping policies. Unclaimed memories use identity passthrough;
    /// omitting this field or using an empty list makes the whole map
    /// passthrough. Each memory may appear at most once here, but may be reused
    /// by other address spaces.
    pub address_regions: Option<Vec<AddressRegionSection>>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProcessingElementSection {
    pub name: String,
    pub clock: Option<String>,
    /// Name of the virtual address space used for this PE's memory accesses.
    pub address_space: String,
    pub config: ProcessingElementConfigSection,
}

/// Serialized processing-element settings and compute capabilities.
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProcessingElementConfigSection {
    pub num_active_requests: Option<usize>,
    pub overhead_size_bytes: Option<usize>,
    /// Scratchpad capacity in bytes, using the default when omitted.
    #[serde(default, deserialize_with = "parse_optional_u64_byte_str")]
    pub sram_bytes: Option<u64>,
    /// Execution units and their scalar or matrix capabilities.
    pub compute: Option<ComputeConfig>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CacheSection {
    pub coherency_managers: Option<Vec<String>>,
    pub name: String,
    pub clock: Option<String>,
    pub config: CacheConfigSection,
}

#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CacheConfigSection {
    pub bw_bytes_per_tick: Option<usize>,
    pub line_size_bytes: Option<usize>,
    /// Maximum tracked original read requests (parents); default 64.
    pub max_inflight_parents: Option<usize>,
    /// Maximum downstream line reads awaiting responses (fills); default 64.
    pub max_inflight_fills: Option<usize>,
    pub num_ways: Option<usize>,
    pub num_sets: Option<usize>,
    pub delay_ticks: Option<usize>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct FabricSection {
    pub name: String,
    pub clock: Option<String>,
    pub kind: FabricKind,
    pub columns: usize,
    pub rows: usize,
    pub config: FabricConfigSection,
}

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FabricConfigSection {
    pub fabric_ports_per_node: Option<usize>,
    pub ticks_per_hop: Option<usize>,
    pub ticks_overhead: Option<usize>,
    pub rx_buffer_bytes: Option<usize>,
    pub tx_buffer_bytes: Option<usize>,
    pub port_bits_per_tick: Option<usize>,
    /// Optional independent directional interior service; Routed fabrics only.
    pub internal_link_bits_per_tick: Option<usize>,
    pub routing: Option<FabricRoutingAlgorithm>,
    pub port_selection: Option<FabricPortSelection>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct MemorySection {
    pub name: String,
    pub clock: Option<String>,
    pub kind: MemoryKind,
    #[serde(deserialize_with = "parse_u64_byte_str")]
    pub base_address: u64,
    pub config: MemoryConfigSection,
}

#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryConfigSection {
    #[serde(deserialize_with = "parse_u64_byte_str")]
    pub capacity_bytes: u64,
    pub bw_bytes_per_tick: Option<usize>,
    pub delay_ticks: Option<usize>,
}

#[derive(Copy, Clone, Debug, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum FabricKind {
    Functional,
    Routed,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    HBM,
    DDR,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ConnectSection {
    pub connect: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CoherencyManagerSection {
    pub name: String,
    pub clock: Option<String>,
    pub memory_map: String,
    pub config: CoherencyManagerConfigSection,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct CoherencyManagerConfigSection {
    pub line_size_bytes: Option<usize>,
    /// Positive directory work budget per tick; omitted means unlimited.
    pub operations_per_tick: Option<usize>,
}

/// Same as `parse_u64_byte_str` but returns a `usize`.
pub fn parse_usize_byte_str<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    let value = parse_u64_byte_str(deserializer)?;
    usize::try_from(value)
        .map_err(|error| Error::custom(format!("{value} cannot be represented as usize: {error}")))
}

/// Same as `parse_u64_byte_str` but returns a `Option<u64>`.
pub fn parse_optional_u64_byte_str<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(parse_u64_byte_str(deserializer)?))
}

/// Parse a value which could be an integer or a string and return u64 value
///
/// The string can be a hex string with underscores or a Byte string that
/// specifies units. Some examples are:
///  0x10000000
///  0x1000_0000
///  10B
///  10M, 10MB, 10MiB
///
/// Or specified as number of bits in which case the number returned will be the
/// number of bytes:
///  80b, 80Mb, 80Mbit
pub fn parse_u64_byte_str<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    // We need to first deserialize to a generic `Value` so that we can
    // support the case where it is already a u64.
    let value: Value = Deserialize::deserialize(deserializer)?;

    if let Some(number) = value.as_u64() {
        // It already is a u64, so simply return that
        return Ok(number);
    }

    let s = match value.as_str() {
        Some(s) => s.to_owned(),
        None => {
            return Err(Error::custom(format!(
                "'{value:?}': Unsupported type for Deserialize (should be u64 or String)"
            )));
        }
    };

    // Convert to lowercase in order to standardise any 0x prefix
    let lowercase = s.to_lowercase();

    if lowercase.starts_with("0x") {
        let without_underscore = lowercase.replace('_', "");
        let without_0x = without_underscore.trim_start_matches("0x");
        u64::from_str_radix(without_0x, 16)
            .map_err(|e| Error::custom(format!("Unable to parse {s} as hex string: {e}")))
    } else {
        // Don't ignore case so that bit (b) and Byte (B) can be distinguished
        let ignore_case = false;
        let num_bytes = Byte::parse_str(&s, ignore_case)
            .map_err(|e| Error::custom(format!("Unable to parse {s} as Byte string: {e}")))?;
        Ok(num_bytes.as_u64())
    }
}
