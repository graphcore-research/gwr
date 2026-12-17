// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

use std::collections::BTreeMap;

use gwr_models::processing_element::compute::{
    CapabilityConfig, CapabilityKind, ComputeConfig, ExecutionUnitConfig, OperationClass,
};
pub(crate) use gwr_platform::types::{
    AddressSpaceSection, CacheConfigSection, CacheSection, ClockSection, ConnectSection,
    FabricConfigSection, FabricKind, FabricSection, MemoryConfigSection, MemoryKind,
    MemoryMapSection, MemorySection, PlatformConfig, ProcessingElementConfigSection,
    ProcessingElementSection,
};

const BASIC_OPERATION_CLASSES: [&str; 3] = ["add", "mul", "compare"];

pub(crate) fn platform() -> PlatformConfig {
    PlatformConfig {
        coherency_managers: None,
        clocks: vec![ClockSection {
            name: "default".to_string(),
            frequency_mhz: 1000.0,
        }],
        default_clock: "default".to_string(),
        operation_classes: basic_classes(),
        memory_maps: Vec::new(),
        address_spaces: Vec::new(),
        defaults: None,
        processing_elements: None,
        caches: None,
        fabrics: None,
        memories: None,
        connections: None,
    }
}

pub(crate) fn basic_classes() -> BTreeMap<String, OperationClass> {
    BASIC_OPERATION_CLASSES
        .into_iter()
        .map(|name| {
            (
                name.into(),
                OperationClass {
                    operations: vec![name.into()],
                    arity: 2,
                    flops_per_op: 1,
                },
            )
        })
        .collect()
}

pub(crate) fn memory(name: &str, base_address: u64, capacity_bytes: u64) -> MemorySection {
    MemorySection {
        clock: None,
        name: name.to_string(),
        kind: MemoryKind::HBM,
        base_address,
        config: MemoryConfigSection {
            capacity_bytes,
            bw_bytes_per_tick: None,
            delay_ticks: None,
        },
    }
}

pub(crate) fn address_space(name: &str, memory_map: &str) -> AddressSpaceSection {
    AddressSpaceSection {
        name: name.to_string(),
        memory_map: memory_map.to_string(),
        access_bytes: None,
        address_regions: None,
    }
}

pub(crate) fn processing_element(name: &str, address_space: &str) -> ProcessingElementSection {
    ProcessingElementSection {
        clock: None,
        name: name.to_string(),
        address_space: address_space.to_string(),
        config: ProcessingElementConfigSection {
            num_active_requests: None,
            overhead_size_bytes: None,
            sram_bytes: None,
            compute: Some(basic_compute()),
        },
    }
}

pub(crate) fn memory_map(name: &str, devices: &[&str]) -> MemoryMapSection {
    MemoryMapSection {
        name: name.to_string(),
        devices: devices.iter().map(|name| (*name).to_string()).collect(),
    }
}

pub(crate) fn basic_compute() -> ComputeConfig {
    ComputeConfig {
        execution_units: BTreeMap::from([(
            "alu".into(),
            ExecutionUnitConfig {
                matrix_accumulator_capacity_bytes: None,
                capabilities: BASIC_OPERATION_CLASSES
                    .into_iter()
                    .map(|class| CapabilityConfig {
                        kind: CapabilityKind::Scalar,
                        class: class.into(),
                        input_dtypes: None,
                        ops_per_tick: 16.0,
                    })
                    .collect(),
            },
        )]),
    }
}

pub(crate) fn cache(name: &str) -> CacheSection {
    CacheSection {
        coherency_managers: None,
        clock: None,
        name: name.to_string(),
        config: CacheConfigSection {
            max_inflight_parents: None,
            max_inflight_fills: None,
            bw_bytes_per_tick: None,
            line_size_bytes: None,
            num_ways: None,
            num_sets: None,
            delay_ticks: None,
        },
    }
}

pub(crate) fn fabric(name: &str) -> FabricSection {
    FabricSection {
        clock: None,
        name: name.to_string(),
        kind: FabricKind::Functional,
        columns: 1,
        rows: 1,
        config: FabricConfigSection {
            fabric_ports_per_node: Some(2),
            ticks_per_hop: None,
            ticks_overhead: None,
            rx_buffer_bytes: None,
            tx_buffer_bytes: None,
            port_bits_per_tick: None,
            internal_link_bits_per_tick: None,
            routing: None,
            port_selection: None,
        },
    }
}

pub(crate) fn connection(from: &str, to: &str) -> ConnectSection {
    ConnectSection {
        connect: vec![from.to_string(), to.to_string()],
    }
}
