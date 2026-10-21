// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

//! This module emits YAML manually rather than relying on a generic serializer.
//! We need robust anchor/alias output for repeated structures, and that is key
//! to keeping generated platform files readable and editable by hand.

use std::error::Error;
use std::fmt;
use std::fmt::{Display, Write as _};
use std::str::from_utf8;

use serde::Serialize;
use yaml_serde::{Value, to_string, to_value};

use crate::types::{
    AddressRegionSection, CacheConfigSection, PlatformConfig, ProcessingElementConfigSection,
};

/// Validate the clock domains and serialize a platform configuration as YAML.
pub fn platform_to_yaml_str(platform: &PlatformConfig) -> Result<String, Box<dyn Error>> {
    platform.resolve_clocks()?;
    let mut out = emit_clocks(platform)?;

    emit_optional_section(&mut out, emit_operation_classes(platform)?);
    emit_optional_section(&mut out, emit_memory_maps(platform)?);
    emit_optional_section(&mut out, emit_address_spaces(platform)?);
    emit_optional_section(&mut out, emit_processing_elements(platform)?);
    emit_optional_section(&mut out, emit_fabrics(platform)?);
    emit_optional_section(&mut out, emit_caches(platform)?);
    emit_optional_section(&mut out, emit_memories(platform)?);
    emit_optional_section(&mut out, emit_connections(platform)?);
    emit_optional_section(&mut out, emit_coherency_managers(platform)?);

    Ok(out)
}

/// Quote clock names so YAML syntax and line separators preserve the string.
fn quoted_clock_name(name: &str) -> Result<String, fmt::Error> {
    let mut out = String::from("\"");
    for character in name.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                write!(out, "\\u{:04x}", u32::from(c))?;
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

fn emit_clocks(platform: &PlatformConfig) -> Result<String, fmt::Error> {
    let mut out = start_section("clocks")?;
    for clock in &platform.clocks {
        emit_line(
            &mut out,
            format_args!("- name: {}", quoted_clock_name(&clock.name)?),
            1,
        )?;
        emit_kv(&mut out, "frequency_mhz", clock.frequency_mhz, 2)?;
    }
    emit_kv(
        &mut out,
        "default_clock",
        quoted_clock_name(&platform.default_clock)?,
        0,
    )?;
    Ok(out)
}

fn emit_clock_assignment(out: &mut String, clock: Option<&str>) -> Result<(), fmt::Error> {
    if let Some(clock) = clock {
        emit_kv(out, "clock", quoted_clock_name(clock)?, 2)?;
    }
    Ok(())
}

fn emit_operation_classes(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    if platform.operation_classes.is_empty() {
        return Ok(None);
    }

    let mut classes = start_section("operation_classes")?;
    for line in to_string(&platform.operation_classes)?.lines() {
        emit_line(&mut classes, line, 1)?;
    }

    Ok(Some(classes))
}

fn emit_memory_maps(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    if platform.memory_maps.is_empty() {
        return Ok(Some(String::from("memory_maps: []\n")));
    }

    let mut out = start_section("memory_maps")?;

    for memory_map in &platform.memory_maps {
        emit_line(&mut out, format_args!("- name: {}", memory_map.name), 1)?;
        emit_line(&mut out, "devices:", 2)?;
        for range in &memory_map.devices {
            emit_line(&mut out, format_args!("- {range}"), 3)?;
        }
    }
    Ok(Some(out))
}

fn emit_address_spaces(
    platform: &PlatformConfig,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    if platform.address_spaces.is_empty() {
        return Ok(None);
    }

    let mut out = start_section("address_spaces")?;

    for address_space in &platform.address_spaces {
        emit_line(&mut out, format_args!("- name: {}", address_space.name), 1)?;
        emit_kv(&mut out, "memory_map", &address_space.memory_map, 2)?;
        emit_optional_kv(&mut out, "access_bytes", address_space.access_bytes, 2)?;
        if let Some(regions) = &address_space.address_regions {
            if regions.is_empty() {
                emit_line(&mut out, "address_regions: []", 2)?;
                continue;
            }
            emit_line(&mut out, "address_regions:", 2)?;
            for region in regions {
                match region {
                    AddressRegionSection::Striped { devices } => {
                        emit_line(&mut out, "- policy: striped", 3)?;
                        emit_line(&mut out, "devices:", 4)?;
                        for device in devices {
                            emit_line(&mut out, format_args!("- {device}"), 5)?;
                        }
                    }
                }
            }
        }
    }
    Ok(Some(out))
}

fn emit_processing_elements(
    platform: &PlatformConfig,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let Some(processing_elements) = &platform.processing_elements else {
        return Ok(None);
    };

    let mut out = start_section("processing_elements")?;

    let mut unique_configs: Vec<ProcessingElementConfigSection> = Vec::new();
    for pe in processing_elements {
        if !unique_configs.iter().any(|cfg| cfg == &pe.config) {
            unique_configs.push(pe.config.clone());
        }
    }
    let mut emitted_anchors = vec![false; unique_configs.len()];

    for pe in processing_elements {
        let config = &pe.config;
        let config_idx = unique_configs
            .iter()
            .position(|cfg| cfg == config)
            .ok_or("PE config not found in unique configs")?;
        let anchor = format!("pe_config_{config_idx}");

        emit_line(&mut out, format_args!("- name: {}", pe.name), 1)?;
        emit_clock_assignment(&mut out, pe.clock.as_deref())?;
        emit_line(
            &mut out,
            format_args!("address_space: {}", pe.address_space),
            2,
        )?;
        if emitted_anchors[config_idx] {
            emit_line(&mut out, format_args!("config: *{anchor}"), 2)?;
        } else {
            emitted_anchors[config_idx] = true;
            if config.num_active_requests.is_none()
                && config.overhead_size_bytes.is_none()
                && config.sram_bytes.is_none()
                && config.compute.is_none()
            {
                emit_line(&mut out, format_args!("config: &{anchor} {{}}"), 2)?;
            } else {
                emit_line(&mut out, format_args!("config: &{anchor}"), 2)?;
                emit_optional_kv(
                    &mut out,
                    "num_active_requests",
                    config.num_active_requests,
                    3,
                )?;
                emit_optional_kv(
                    &mut out,
                    "overhead_size_bytes",
                    config.overhead_size_bytes,
                    3,
                )?;
                emit_optional_kv(
                    &mut out,
                    "sram_bytes",
                    config.sram_bytes.map(u64_hex_str),
                    3,
                )?;
                if let Some(compute) = &config.compute {
                    emit_line(&mut out, "compute:", 3)?;
                    for line in to_string(compute)?.lines() {
                        emit_line(&mut out, line, 4)?;
                    }
                }
            }
        }
    }
    Ok(Some(out))
}

fn emit_fabrics(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    let Some(fabrics) = &platform.fabrics else {
        return Ok(None);
    };

    let mut out = start_section("fabrics")?;

    for fabric in fabrics {
        emit_line(&mut out, format_args!("- name: {}", fabric.name), 1)?;
        emit_clock_assignment(&mut out, fabric.clock.as_deref())?;
        emit_line(
            &mut out,
            format_args!("kind: {}", serializable_to_str(&fabric.kind)?),
            2,
        )?;
        emit_kv(&mut out, "columns", fabric.columns, 2)?;
        emit_kv(&mut out, "rows", fabric.rows, 2)?;
        let config = &fabric.config;
        if config.fabric_ports_per_node.is_none()
            && config.ticks_per_hop.is_none()
            && config.ticks_overhead.is_none()
            && config.rx_buffer_bytes.is_none()
            && config.tx_buffer_bytes.is_none()
            && config.port_bits_per_tick.is_none()
            && config.internal_link_bits_per_tick.is_none()
            && config.routing.is_none()
            && config.port_selection.is_none()
        {
            emit_line(&mut out, "config: {}", 2)?;
            continue;
        }
        emit_line(&mut out, "config:", 2)?;
        emit_optional_kv(
            &mut out,
            "fabric_ports_per_node",
            config.fabric_ports_per_node,
            3,
        )?;
        emit_optional_kv(&mut out, "ticks_per_hop", config.ticks_per_hop, 3)?;
        emit_optional_kv(&mut out, "ticks_overhead", config.ticks_overhead, 3)?;
        emit_optional_kv(&mut out, "rx_buffer_bytes", config.rx_buffer_bytes, 3)?;
        emit_optional_kv(&mut out, "tx_buffer_bytes", config.tx_buffer_bytes, 3)?;
        emit_optional_kv(&mut out, "port_bits_per_tick", config.port_bits_per_tick, 3)?;
        emit_optional_kv(
            &mut out,
            "internal_link_bits_per_tick",
            config.internal_link_bits_per_tick,
            3,
        )?;
        if let Some(routing) = config.routing {
            emit_line(
                &mut out,
                format_args!("routing: {}", serializable_to_str(&routing)?),
                3,
            )?;
        }
        if let Some(port_selection) = fabric.config.port_selection {
            emit_line(
                &mut out,
                format_args!("port_selection: {}", serializable_to_str(&port_selection)?),
                3,
            )?;
        }
    }
    Ok(Some(out))
}

fn emit_caches(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    let Some(caches) = &platform.caches else {
        return Ok(None);
    };

    let mut out = start_section("caches")?;

    let mut unique_configs: Vec<CacheConfigSection> = Vec::new();
    for cache in caches {
        if !unique_configs.iter().any(|cfg| cfg == &cache.config) {
            unique_configs.push(cache.config.clone());
        }
    }
    let mut emitted_anchors = vec![false; unique_configs.len()];

    for cache in caches {
        let config_idx = unique_configs
            .iter()
            .position(|cfg| cfg == &cache.config)
            .ok_or("cache config not found in unique configs")?;
        let anchor = format!("cache_config_{config_idx}");
        let config = &cache.config;

        emit_line(&mut out, format_args!("- name: {}", cache.name), 1)?;
        emit_clock_assignment(&mut out, cache.clock.as_deref())?;
        if let Some(names) = &cache.coherency_managers {
            emit_line(&mut out, "coherency_managers:", 2)?;
            for name in names {
                emit_line(&mut out, format_args!("- {name}"), 3)?;
            }
        }
        if emitted_anchors[config_idx] {
            emit_line(&mut out, format_args!("config: *{anchor}"), 2)?;
        } else {
            emitted_anchors[config_idx] = true;
            if config.bw_bytes_per_tick.is_none()
                && config.line_size_bytes.is_none()
                && config.max_inflight_parents.is_none()
                && config.max_inflight_fills.is_none()
                && config.num_ways.is_none()
                && config.num_sets.is_none()
                && config.delay_ticks.is_none()
            {
                emit_line(&mut out, format_args!("config: &{anchor} {{}}"), 2)?;
            } else {
                emit_line(&mut out, format_args!("config: &{anchor}"), 2)?;
                emit_optional_kv(&mut out, "bw_bytes_per_tick", config.bw_bytes_per_tick, 3)?;
                emit_optional_kv(&mut out, "line_size_bytes", config.line_size_bytes, 3)?;
                emit_optional_kv(
                    &mut out,
                    "max_inflight_parents",
                    config.max_inflight_parents,
                    3,
                )?;
                emit_optional_kv(&mut out, "max_inflight_fills", config.max_inflight_fills, 3)?;
                emit_optional_kv(&mut out, "num_ways", config.num_ways, 3)?;
                emit_optional_kv(&mut out, "num_sets", config.num_sets, 3)?;
                emit_optional_kv(&mut out, "delay_ticks", config.delay_ticks, 3)?;
            }
        }
    }
    Ok(Some(out))
}

fn emit_memories(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    let Some(memories) = &platform.memories else {
        return Ok(None);
    };

    let mut out = start_section("memories")?;

    for memory in memories {
        emit_line(&mut out, format_args!("- name: {}", memory.name), 1)?;
        emit_clock_assignment(&mut out, memory.clock.as_deref())?;
        emit_line(
            &mut out,
            format_args!("kind: {}", serializable_to_str(&memory.kind)?),
            2,
        )?;
        emit_kv(
            &mut out,
            "base_address",
            u64_hex_str(memory.base_address),
            2,
        )?;
        emit_line(&mut out, "config:", 2)?;
        emit_kv(
            &mut out,
            "capacity_bytes",
            u64_hex_str(memory.config.capacity_bytes),
            3,
        )?;
        emit_optional_kv(
            &mut out,
            "bw_bytes_per_tick",
            memory.config.bw_bytes_per_tick,
            3,
        )?;
        emit_optional_kv(&mut out, "delay_ticks", memory.config.delay_ticks, 3)?;
    }
    Ok(Some(out))
}

fn emit_coherency_managers(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    let Some(managers) = &platform.coherency_managers else {
        return Ok(None);
    };
    let mut out = start_section("coherency_managers")?;
    for manager in managers {
        emit_line(&mut out, format_args!("- name: {}", manager.name), 1)?;
        emit_clock_assignment(&mut out, manager.clock.as_deref())?;
        emit_kv(&mut out, "memory_map", &manager.memory_map, 2)?;
        if manager.config.line_size_bytes.is_some() || manager.config.operations_per_tick.is_some()
        {
            emit_line(&mut out, "config:", 2)?;
            emit_optional_kv(
                &mut out,
                "line_size_bytes",
                manager.config.line_size_bytes,
                3,
            )?;
            emit_optional_kv(
                &mut out,
                "operations_per_tick",
                manager.config.operations_per_tick,
                3,
            )?;
        } else {
            emit_line(&mut out, "config: {}", 2)?;
        }
    }
    Ok(Some(out))
}

/// Format a `u64` as lowercase hexadecimal with a `0x` prefix and underscores
/// inserted every 4 hex digits (grouped from the right).
///
/// Examples:
/// - `0x1000000` -> `0x100_0000`
/// - `0x100000000` -> `0x1_0000_0000`
fn u64_hex_str(v: u64) -> String {
    let hex = format!("{v:x}");
    let mut out = String::with_capacity(2 + hex.len() + ((hex.len().saturating_sub(1)) / 4));
    out.push_str("0x");

    let first_group_len = match hex.len() % 4 {
        0 => 4,
        n => n,
    };
    out.push_str(&hex[..first_group_len]);
    for chunk in hex.as_bytes()[first_group_len..].chunks(4) {
        out.push('_');
        // `hex` is a String, so each byte chunk should be UTF-8.
        out.push_str(from_utf8(chunk).expect("hex chunk should be utf-8"));
    }

    out
}

fn emit_optional_kv<T: Display>(
    out: &mut String,
    key: &str,
    value: Option<T>,
    indent_level: usize,
) -> Result<(), fmt::Error> {
    if let Some(v) = value {
        emit_kv(out, key, v, indent_level)?;
    }
    Ok(())
}

fn emit_kv<T: Display>(
    out: &mut String,
    key: &str,
    value: T,
    indent_level: usize,
) -> Result<(), fmt::Error> {
    emit_line(out, format_args!("{key}: {value}"), indent_level)
}

fn serializable_to_str<T: Serialize>(value: &T) -> Result<String, Box<dyn Error>> {
    match to_value(value)? {
        Value::String(s) => Ok(s),
        other => Err(format!("expected type to serialize a string, got: {other:?}").into()),
    }
}

fn emit_connections(platform: &PlatformConfig) -> Result<Option<String>, Box<dyn Error>> {
    let Some(connections) = &platform.connections else {
        return Ok(None);
    };

    let mut out = start_section("connections")?;

    for connection in connections {
        emit_line(&mut out, "- connect:", 1)?;
        for endpoint in &connection.connect {
            if endpoint == "null" {
                emit_line(&mut out, "- 'null'", 3)?;
            } else {
                emit_line(&mut out, format_args!("- {endpoint}"), 3)?;
            }
        }
    }
    Ok(Some(out))
}

fn start_section(section: &str) -> Result<String, fmt::Error> {
    let mut out = String::new();
    emit_line(&mut out, format_args!("{section}:"), 0)?;
    Ok(out)
}

fn emit_line(out: &mut String, line: impl Display, indent_level: usize) -> Result<(), fmt::Error> {
    writeln!(out, "{}{line}", "  ".repeat(indent_level))
}

fn emit_optional_section(out: &mut String, section: Option<String>) {
    if let Some(section) = section {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&section);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gwr_models::fabric::FabricPortSelection;
    use gwr_models::fabric::node::FabricRoutingAlgorithm;
    use gwr_models::processing_element::compute::{
        CapabilityConfig, CapabilityKind, ComputeConfig, ExecutionUnitConfig,
    };
    use yaml_serde::from_str;

    use super::platform_to_yaml_str;
    use crate::types::{
        AddressRegionSection, AddressSpaceSection, CacheConfigSection, CacheSection, ClockSection,
        ConnectSection, FabricConfigSection, FabricKind, FabricSection, MemoryConfigSection,
        MemoryKind, MemoryMapSection, MemorySection, PlatformConfig,
        ProcessingElementConfigSection, ProcessingElementSection,
    };

    #[test]
    fn emitted_null_endpoint_is_a_yaml_string_and_round_trips() {
        let platform = PlatformConfig {
            clocks: test_clocks(),
            default_clock: "default".to_string(),
            operation_classes: BTreeMap::new(),
            coherency_managers: None,
            memory_maps: vec![test_memory_map()],
            address_spaces: Vec::new(),
            defaults: None,
            processing_elements: None,
            caches: None,
            fabrics: None,
            memories: None,
            connections: Some(vec![ConnectSection {
                connect: vec!["null".to_string(), "cache.l1.dev".to_string()],
            }]),
        };

        let yaml = platform_to_yaml_str(&platform).unwrap();
        let parsed: yaml_serde::Value = yaml_serde::from_str(&yaml).unwrap();
        assert_eq!(
            parsed["connections"][0]["connect"][0].as_str(),
            Some("null")
        );

        let round_trip: PlatformConfig = yaml_serde::from_str(&yaml).unwrap();
        assert_eq!(round_trip.connections.unwrap()[0].connect[0], "null");
    }

    fn vector_compute_config(add: f64, mul: f64, compare: f64) -> ComputeConfig {
        ComputeConfig {
            execution_units: BTreeMap::from([(
                "alu".into(),
                ExecutionUnitConfig {
                    matrix_accumulator_capacity_bytes: None,
                    capabilities: [("add", add), ("mul", mul), ("compare", compare)]
                        .into_iter()
                        .map(|(class, ops_per_tick)| CapabilityConfig {
                            kind: CapabilityKind::Scalar,
                            class: class.into(),
                            input_dtypes: None,
                            ops_per_tick,
                        })
                        .collect(),
                },
            )]),
        }
    }

    #[test]
    fn round_trips_address_space_regions() {
        for (case, address_regions) in [
            ("omitted", None),
            ("empty", Some(Vec::new())),
            (
                "striped",
                Some(vec![
                    AddressRegionSection::Striped {
                        devices: vec!["hbm1".to_string(), "hbm0".to_string()],
                    },
                    AddressRegionSection::Striped {
                        devices: vec!["hbm3".to_string(), "hbm2".to_string()],
                    },
                ]),
            ),
        ] {
            let platform = PlatformConfig {
                clocks: test_clocks(),
                default_clock: "default".to_string(),
                operation_classes: BTreeMap::new(),
                coherency_managers: None,
                memory_maps: vec![MemoryMapSection {
                    name: "memory_map".to_string(),
                    devices: vec![
                        "hbm0".to_string(),
                        "hbm1".to_string(),
                        "hbm2".to_string(),
                        "hbm3".to_string(),
                    ],
                }],
                address_spaces: vec![AddressSpaceSection {
                    address_regions,
                    ..test_address_space("as0", Some(64))
                }],
                defaults: None,
                processing_elements: None,
                caches: None,
                fabrics: None,
                memories: None,
                connections: None,
            };

            let yaml = platform_to_yaml_str(&platform)
                .unwrap_or_else(|error| panic!("{case}: YAML generation failed: {error}"));
            let round_trip: PlatformConfig = yaml_serde::from_str(&yaml)
                .unwrap_or_else(|error| panic!("{case}: YAML deserialization failed: {error}"));
            assert_eq!(round_trip.address_spaces, platform.address_spaces, "{case}");
        }
    }

    #[test]
    fn emits_distinct_pe_config_anchors_for_distinct_configs() {
        let shared_config = ProcessingElementConfigSection {
            num_active_requests: Some(8),
            overhead_size_bytes: None,
            sram_bytes: Some(0x0010_0000),
            compute: Some(vector_compute_config(16.0, 4.0, 16.0)),
        };
        let unique_config = ProcessingElementConfigSection {
            num_active_requests: Some(16),
            overhead_size_bytes: Some(12),
            sram_bytes: Some(0x0020_0000),
            compute: Some(vector_compute_config(32.0, 8.0, 16.0)),
        };
        let platform = PlatformConfig {
            clocks: test_clocks(),
            default_clock: "default".to_string(),
            coherency_managers: None,
            operation_classes: BTreeMap::new(),
            memory_maps: vec![test_memory_map()],
            address_spaces: vec![
                test_address_space("shared_space", Some(32)),
                test_address_space("unique_space", Some(64)),
            ],
            defaults: None,
            processing_elements: Some(vec![
                ProcessingElementSection {
                    clock: None,
                    name: "pe0".to_string(),
                    address_space: "shared_space".to_string(),
                    config: shared_config.clone(),
                },
                ProcessingElementSection {
                    clock: None,
                    name: "pe1".to_string(),
                    address_space: "unique_space".to_string(),
                    config: unique_config.clone(),
                },
                ProcessingElementSection {
                    clock: None,
                    name: "pe2".to_string(),
                    address_space: "shared_space".to_string(),
                    config: shared_config.clone(),
                },
            ]),
            caches: None,
            fabrics: None,
            memories: None,
            connections: None,
        };

        let yaml = platform_to_yaml_str(&platform).expect("yaml generation should succeed");

        assert!(yaml.contains("config: &pe_config_0"));
        assert!(yaml.contains("config: &pe_config_1"));
        assert!(yaml.contains("config: *pe_config_0"));
        assert!(!yaml.contains("*pe_config_1\n  - name: pe2"));

        let round_trip: PlatformConfig =
            from_str(&yaml).expect("generated yaml should deserialize");
        let pes = round_trip
            .processing_elements
            .expect("processing elements should be present");
        assert_eq!(round_trip.memory_maps.len(), 1);
        assert_eq!(round_trip.memory_maps[0].name, "memory_map");
        assert_eq!(round_trip.memory_maps[0].devices.len(), 1);
        assert_eq!(round_trip.memory_maps[0].devices[0], "hbm0");
        assert_eq!(round_trip.address_spaces.len(), 2);
        assert_eq!(
            round_trip.address_spaces[0],
            test_address_space("shared_space", Some(32))
        );
        assert_eq!(
            round_trip.address_spaces[1],
            test_address_space("unique_space", Some(64))
        );
        assert_eq!(pes[0].address_space, "shared_space");
        assert_eq!(pes[1].address_space, "unique_space");
        assert_eq!(pes[2].address_space, "shared_space");
        assert_eq!(pes[0].config, shared_config);
        assert_eq!(pes[1].config, unique_config);
        assert_eq!(pes[2].config, shared_config);
    }

    #[test]
    fn emits_empty_pe_and_cache_configs_as_inline_maps() {
        let empty_pe_config = ProcessingElementConfigSection {
            num_active_requests: None,
            overhead_size_bytes: None,
            sram_bytes: None,
            compute: None,
        };
        let empty_cache_config = CacheConfigSection {
            bw_bytes_per_tick: None,
            line_size_bytes: None,
            max_inflight_parents: None,
            max_inflight_fills: None,
            num_ways: None,
            num_sets: None,
            delay_ticks: None,
        };
        let platform = PlatformConfig {
            clocks: test_clocks(),
            default_clock: "default".to_string(),
            coherency_managers: None,
            operation_classes: BTreeMap::new(),
            memory_maps: vec![test_memory_map()],
            address_spaces: vec![test_address_space("address_space", None)],
            defaults: None,
            processing_elements: Some(vec![ProcessingElementSection {
                clock: None,
                name: "pe0".to_string(),
                address_space: "address_space".to_string(),
                config: empty_pe_config.clone(),
            }]),
            caches: Some(vec![
                CacheSection {
                    clock: None,
                    coherency_managers: None,
                    name: "l1a".to_string(),
                    config: empty_cache_config.clone(),
                },
                CacheSection {
                    clock: None,
                    coherency_managers: None,
                    name: "l1b".to_string(),
                    config: empty_cache_config.clone(),
                },
            ]),
            fabrics: None,
            memories: None,
            connections: Some(vec![ConnectSection {
                connect: vec!["pe.pe0".to_string(), "cache.l1a.dev".to_string()],
            }]),
        };

        let yaml = platform_to_yaml_str(&platform).expect("yaml generation should succeed");

        assert!(yaml.contains("config: &pe_config_0 {}"));
        assert!(yaml.contains("config: &cache_config_0 {}"));
        assert!(yaml.contains("config: *cache_config_0"));

        let round_trip: PlatformConfig =
            from_str(&yaml).expect("generated yaml should deserialize");
        let pe = &round_trip
            .processing_elements
            .expect("processing elements should be present")[0];
        let caches = round_trip.caches.expect("caches should be present");
        assert_eq!(round_trip.memory_maps[0].name, "memory_map");
        assert_eq!(
            round_trip.address_spaces[0],
            test_address_space("address_space", None)
        );
        assert_eq!(pe.address_space, "address_space");
        assert_eq!(pe.config, empty_pe_config);
        assert_eq!(caches[0].config, empty_cache_config);
        assert_eq!(caches[1].config, empty_cache_config);
    }

    #[test]
    fn emits_fabric_and_memory_configs() {
        let fabric_config = FabricConfigSection {
            fabric_ports_per_node: Some(2),
            ticks_per_hop: Some(3),
            ticks_overhead: Some(4),
            rx_buffer_bytes: Some(5),
            tx_buffer_bytes: Some(6),
            port_bits_per_tick: Some(7),
            internal_link_bits_per_tick: None,
            routing: Some(FabricRoutingAlgorithm::RowFirst),
            port_selection: None,
        };
        let memory_config = MemoryConfigSection {
            capacity_bytes: 0x2000,
            bw_bytes_per_tick: Some(8),
            delay_ticks: Some(9),
        };
        let platform = PlatformConfig {
            clocks: test_clocks(),
            default_clock: "default".to_string(),
            coherency_managers: None,
            operation_classes: BTreeMap::new(),
            memory_maps: vec![test_memory_map()],
            address_spaces: Vec::new(),
            defaults: None,
            processing_elements: None,
            caches: None,
            fabrics: Some(vec![FabricSection {
                clock: None,
                name: "fabric0".to_string(),
                kind: FabricKind::Functional,
                columns: 2,
                rows: 3,
                config: fabric_config.clone(),
            }]),
            memories: Some(vec![MemorySection {
                clock: None,
                name: "hbm0".to_string(),
                kind: MemoryKind::HBM,
                base_address: 0x1000,
                config: memory_config.clone(),
            }]),
            connections: None,
        };

        let yaml = platform_to_yaml_str(&platform).expect("yaml generation should succeed");

        let round_trip: PlatformConfig =
            from_str(&yaml).expect("generated yaml should deserialize");
        let fabric = &round_trip.fabrics.expect("fabric should be present")[0];
        let memory = &round_trip.memories.expect("memory should be present")[0];
        assert_eq!(fabric.columns, 2);
        assert_eq!(fabric.rows, 3);
        assert_eq!(fabric.config, fabric_config);
        assert_eq!(memory.base_address, 0x1000);
        assert_eq!(memory.config, memory_config);
    }

    #[test]
    fn emits_fabric_port_selection_inside_config() {
        let only_port_selection = FabricConfigSection {
            fabric_ports_per_node: None,
            ticks_per_hop: None,
            ticks_overhead: None,
            rx_buffer_bytes: None,
            tx_buffer_bytes: None,
            port_bits_per_tick: None,
            internal_link_bits_per_tick: None,
            routing: None,
            port_selection: Some(FabricPortSelection::SourceIdModulo),
        };
        let mixed_config = FabricConfigSection {
            routing: Some(FabricRoutingAlgorithm::RowFirst),
            ..only_port_selection.clone()
        };
        let platform = PlatformConfig {
            clocks: test_clocks(),
            default_clock: "default".to_string(),
            coherency_managers: None,
            operation_classes: BTreeMap::new(),
            memory_maps: vec![test_memory_map()],
            address_spaces: Vec::new(),
            defaults: None,
            processing_elements: None,
            caches: None,
            fabrics: Some(vec![
                FabricSection {
                    clock: None,
                    name: "fabric0".to_string(),
                    kind: FabricKind::Functional,
                    columns: 2,
                    rows: 3,
                    config: only_port_selection.clone(),
                },
                FabricSection {
                    clock: None,
                    name: "fabric1".to_string(),
                    kind: FabricKind::Functional,
                    columns: 4,
                    rows: 5,
                    config: mixed_config.clone(),
                },
            ]),
            memories: None,
            connections: None,
        };

        let yaml = platform_to_yaml_str(&platform).expect("yaml generation should succeed");

        assert!(yaml.contains(
            "- name: fabric0\n    kind: functional\n    columns: 2\n    rows: 3\n    config:\n      port_selection: source-id-modulo"
        ));
        assert!(yaml.contains(
            "- name: fabric1\n    kind: functional\n    columns: 4\n    rows: 5\n    config:\n      routing: row-first\n      port_selection: source-id-modulo"
        ));

        let round_trip: PlatformConfig =
            from_str(&yaml).expect("generated yaml should deserialize");
        let fabrics = round_trip.fabrics.expect("fabrics should be present");
        assert_eq!(fabrics[0].config, only_port_selection);
        assert_eq!(fabrics[1].config, mixed_config);
    }

    fn test_clocks() -> Vec<ClockSection> {
        vec![ClockSection {
            name: "default".to_string(),
            frequency_mhz: 1000.0,
        }]
    }

    fn test_memory_map() -> MemoryMapSection {
        MemoryMapSection {
            name: "memory_map".to_string(),
            devices: vec!["hbm0".to_string()],
        }
    }

    fn test_address_space(name: &str, access_bytes: Option<usize>) -> AddressSpaceSection {
        AddressSpaceSection {
            name: name.to_string(),
            memory_map: "memory_map".to_string(),
            access_bytes,
            address_regions: None,
        }
    }
}
