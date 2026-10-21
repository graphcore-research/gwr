// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{create_dir_all, write};
use std::path::PathBuf;

use clap::Parser;
use gwr_models::fabric::node::FabricRoutingAlgorithm;
use gwr_models::processing_element::compute::{
    CapabilityConfig, CapabilityKind, ComputeConfig, ExecutionUnitConfig, OperationClass,
};
use gwr_models::processing_element::tensors::dtype::DataType;
use gwr_platform::builder::{
    DEFAULT_ADDRESS_SPACE_ACCESS_BYTES, DEFAULT_CACHE_LINE_SIZE_BYTES,
    DEFAULT_FABRIC_PORT_BITS_PER_TICK, DEFAULT_FABRIC_PORTS_PER_NODE, DEFAULT_FABRIC_ROUTING,
    DEFAULT_FABRIC_RX_BUFFER_BYTES, DEFAULT_FABRIC_TICKS_OVERHEAD, DEFAULT_FABRIC_TICKS_PER_HOP,
    DEFAULT_FABRIC_TX_BUFFER_BYTES, DEFAULT_HBM_DELAY_TICKS, DEFAULT_HBM_SIZE_BYTES,
    DEFAULT_PE_NUM_ACTIVE_REQUESTS, DEFAULT_PE_OVERHEAD_SIZE_BYTES, DEFAULT_PE_SRAM_BYTES,
};
use gwr_platform::connection_id::{
    cache_endpoint_id, fabric_port_endpoint_id, mem_endpoint_id, pe_endpoint_id,
};
use gwr_platform::types::{
    AddressSpaceSection, CacheConfigSection, CacheSection, CoherencyManagerConfigSection,
    CoherencyManagerSection, ConnectSection, FabricConfigSection, FabricKind, FabricSection,
    MemoryConfigSection, MemoryKind, MemoryMapSection, MemorySection, PlatformConfig,
    ProcessingElementConfigSection, ProcessingElementSection,
};
use gwr_platform::yaml::platform_to_yaml_str;

const FABRIC_NAME: &str = "fabric0";
const PE_MEMORY_MAP_NAME: &str = "default_memory_map";
const PE_ADDRESS_SPACE_NAME: &str = "default_address_space";
const DEFAULT_PE_ADDS_PER_TICK: f64 = 16.0;
const DEFAULT_PE_MULS_PER_TICK: f64 = 4.0;
const DEFAULT_PE_COMPARES_PER_TICK: f64 = 16.0;
const DEFAULT_PE_MATRIX_MACS_PER_TICK: f64 = 32.0;
const COHERENT_FABRIC_PORTS_PER_NODE: usize = 2;
const COHERENCY_MANAGER_PORT: usize = 1;

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    if let Some(parent) = args.out.parent() {
        create_dir_all(parent)?;
    }
    let platform = build_platform(&args)?;
    write(&args.out, platform_to_yaml_str(&platform)?)?;
    Ok(())
}

fn build_platform(args: &Args) -> Result<PlatformConfig, String> {
    let memory_map = MemoryMapSection {
        name: PE_MEMORY_MAP_NAME.to_string(),
        devices: build_memory_map_ranges(args),
    };
    let pe_config = build_pe_config(args);

    let mut caches = build_caches(args)?;
    if args.use_coherency_managers {
        for cache in caches.iter_mut().flatten() {
            cache.coherency_managers = Some(vec!["cm0".to_owned()]);
        }
    }

    Ok(PlatformConfig {
        clocks: vec![gwr_platform::types::ClockSection {
            name: "default".to_string(),
            frequency_mhz: 1000.0,
        }],
        default_clock: "default".to_string(),
        coherency_managers: args.use_coherency_managers.then(|| {
            vec![CoherencyManagerSection {
                name: "cm0".to_owned(),
                clock: None,
                memory_map: PE_MEMORY_MAP_NAME.to_owned(),
                config: CoherencyManagerConfigSection {
                    line_size_bytes: Some(DEFAULT_CACHE_LINE_SIZE_BYTES),
                    operations_per_tick: None,
                },
            }]
        }),

        operation_classes: BTreeMap::from([
            (
                "add".into(),
                OperationClass {
                    operations: vec!["add".into()],
                    arity: 2,
                    flops_per_op: 1,
                },
            ),
            (
                "mul".into(),
                OperationClass {
                    operations: vec!["mul".into()],
                    arity: 2,
                    flops_per_op: 1,
                },
            ),
            (
                "compare".into(),
                OperationClass {
                    operations: vec!["compare".into(), "maximum".into()],
                    arity: 2,
                    flops_per_op: 1,
                },
            ),
            (
                "matrix".into(),
                OperationClass {
                    operations: vec!["matrix_mac".into()],
                    arity: 2,
                    flops_per_op: 2,
                },
            ),
        ]),
        memory_maps: vec![memory_map],
        address_spaces: vec![AddressSpaceSection {
            name: PE_ADDRESS_SPACE_NAME.to_string(),
            memory_map: PE_MEMORY_MAP_NAME.to_string(),
            access_bytes: Some(args.pe_lsu_access_bytes),
            address_regions: None,
        }],
        defaults: None,
        processing_elements: Some(build_processing_elements(args, &pe_config)?),
        caches,
        fabrics: Some(build_fabrics(args)),
        memories: Some(build_memories(args)),
        connections: Some(build_connections(args)?),
    })
}

fn build_memory_map_ranges(args: &Args) -> Vec<String> {
    (0..args.num_hbms).map(|mm| format!("hbm{mm}")).collect()
}

fn build_fabrics(args: &Args) -> Vec<FabricSection> {
    vec![FabricSection {
        clock: None,
        name: FABRIC_NAME.to_string(),
        kind: args.fabric_model,
        columns: args.num_columns,
        rows: args.num_rows,
        config: FabricConfigSection {
            fabric_ports_per_node: Some(if args.use_coherency_managers {
                COHERENT_FABRIC_PORTS_PER_NODE
            } else {
                DEFAULT_FABRIC_PORTS_PER_NODE
            }),
            ticks_per_hop: Some(DEFAULT_FABRIC_TICKS_PER_HOP),
            ticks_overhead: Some(DEFAULT_FABRIC_TICKS_OVERHEAD),
            rx_buffer_bytes: Some(DEFAULT_FABRIC_RX_BUFFER_BYTES),
            tx_buffer_bytes: Some(DEFAULT_FABRIC_TX_BUFFER_BYTES),
            port_bits_per_tick: Some(DEFAULT_FABRIC_PORT_BITS_PER_TICK),
            internal_link_bits_per_tick: None,
            routing: Some(args.fabric_routing),
            port_selection: None,
        },
    }]
}

fn build_caches(args: &Args) -> Result<Option<Vec<CacheSection>>, String> {
    if args.l1_kib == 0 && args.l2_kib == 0 {
        return Ok(None);
    }

    let mut caches = Vec::new();

    for (column, row) in PeIdGen::new(args)? {
        if args.l1_kib != 0 {
            caches.push(build_cache(
                create_name("l1", column, row),
                args.l1_kib,
                args.l1_bytes_per_tick,
                args.l1_num_ways,
                args.l1_latency,
            ));
        }

        if args.l2_kib != 0 {
            caches.push(build_cache(
                create_name("l2", column, row),
                args.l2_kib,
                args.l2_bytes_per_tick,
                args.l2_num_ways,
                args.l2_latency,
            ));
        }
    }

    Ok(Some(caches))
}

fn build_cache(
    name: String,
    kib: usize,
    bytes_per_tick: usize,
    num_ways: usize,
    latency: usize,
) -> CacheSection {
    let num_sets = (kib * 1024) / num_ways / DEFAULT_CACHE_LINE_SIZE_BYTES;
    CacheSection {
        clock: None,
        coherency_managers: None,
        name,
        config: CacheConfigSection {
            max_inflight_parents: None,
            max_inflight_fills: None,
            bw_bytes_per_tick: Some(bytes_per_tick),
            line_size_bytes: Some(DEFAULT_CACHE_LINE_SIZE_BYTES),
            num_ways: Some(num_ways),
            num_sets: Some(num_sets),
            delay_ticks: Some(latency),
        },
    }
}

fn build_memories(args: &Args) -> Vec<MemorySection> {
    let mut base = args.hbm_base;

    (0..args.num_hbms)
        .map(|i| {
            let mem = MemorySection {
                clock: None,
                name: format!("hbm{i}"),
                kind: MemoryKind::HBM,
                base_address: base as u64,
                config: MemoryConfigSection {
                    capacity_bytes: args.hbm_size as u64,
                    bw_bytes_per_tick: None,
                    delay_ticks: Some(DEFAULT_HBM_DELAY_TICKS),
                },
            };
            base += args.hbm_size;
            mem
        })
        .collect()
}

fn build_connections(args: &Args) -> Result<Vec<ConnectSection>, String> {
    let mut connections = Vec::new();

    for (column, row) in PeIdGen::new(args)? {
        let mut entities = vec![pe_endpoint_id(create_name("pe", column, row))];

        if args.l1_kib != 0 {
            entities.push(cache_endpoint_id(create_name("l1", column, row)));
        }
        if args.l2_kib != 0 {
            entities.push(cache_endpoint_id(create_name("l2", column, row)));
        }

        entities.push(fabric_port_endpoint_id(FABRIC_NAME, column, row, 0));

        for pair in entities.windows(2) {
            connections.push(ConnectSection {
                connect: vec![pair[0].clone(), pair[1].clone()],
            });
        }
    }

    for (i, (column, row)) in HbmIdGen::new(args)?.enumerate() {
        connections.push(ConnectSection {
            connect: vec![
                mem_endpoint_id(format!("hbm{i}")),
                fabric_port_endpoint_id(FABRIC_NAME, column, row, 0),
            ],
        });
    }

    if args.use_coherency_managers {
        for column in 0..args.num_columns {
            for row in 0..args.num_rows {
                connections.push(ConnectSection {
                    connect: vec![
                        if column == 0 && row == 0 {
                            "coherency_manager.cm0".to_owned()
                        } else {
                            "null".to_owned()
                        },
                        fabric_port_endpoint_id(FABRIC_NAME, column, row, COHERENCY_MANAGER_PORT),
                    ],
                });
            }
        }
    }
    Ok(connections)
}

struct HbmIdGen {
    num_rows: usize,
    mem_id: usize,
    max_mem_id: usize,
}

impl HbmIdGen {
    fn new(args: &Args) -> Result<Self, String> {
        args.validate()?;
        let num_nodes = args.num_columns * args.num_rows;
        Ok(Self {
            num_rows: args.num_rows,
            mem_id: num_nodes - args.num_hbms,
            max_mem_id: num_nodes,
        })
    }
}

impl Iterator for HbmIdGen {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        if self.mem_id < self.max_mem_id {
            let mem_id = self.mem_id;
            self.mem_id += 1;
            Some((mem_id / self.num_rows, mem_id % self.num_rows))
        } else {
            None
        }
    }
}

fn build_pe_config(args: &Args) -> ProcessingElementConfigSection {
    ProcessingElementConfigSection {
        num_active_requests: Some(args.pe_active_requests),
        overhead_size_bytes: Some(args.pe_overhead_size_bytes),
        sram_bytes: Some(args.pe_sram_bytes),
        compute: Some(ComputeConfig {
            execution_units: [
                (
                    "alu",
                    vec![
                        ("add", args.pe_adds_per_tick),
                        ("mul", args.pe_muls_per_tick),
                        ("compare", args.pe_compares_per_tick),
                    ],
                ),
                ("matrix", vec![("matrix", args.pe_matrix_macs_per_tick)]),
            ]
            .into_iter()
            .map(|(name, capabilities)| {
                (
                    name.into(),
                    ExecutionUnitConfig {
                        matrix_accumulator_capacity_bytes: None,
                        capabilities: capabilities
                            .into_iter()
                            .map(|(class, ops_per_tick)| CapabilityConfig {
                                class: class.into(),
                                ops_per_tick,
                                input_dtypes: None,
                                kind: if class == "matrix" {
                                    CapabilityKind::Matrix {
                                        accumulator: DataType::Fp32,
                                        matrix_service_tile: None,
                                    }
                                } else {
                                    CapabilityKind::Scalar
                                },
                            })
                            .collect(),
                    },
                )
            })
            .collect(),
        }),
    }
}

fn build_processing_elements(
    args: &Args,
    pe_config: &ProcessingElementConfigSection,
) -> Result<Vec<ProcessingElementSection>, String> {
    Ok(PeIdGen::new(args)?
        .map(|(column, row)| ProcessingElementSection {
            clock: None,
            name: create_name("pe", column, row),
            address_space: PE_ADDRESS_SPACE_NAME.to_string(),
            config: pe_config.clone(),
        })
        .collect())
}

struct PeIdGen {
    num_rows: usize,
    pe_id: usize,
    max_pe_id: usize,
}

impl PeIdGen {
    fn new(args: &Args) -> Result<Self, String> {
        args.validate()?;
        let num_nodes = args.num_columns * args.num_rows;
        Ok(Self {
            num_rows: args.num_rows,
            pe_id: 0,
            max_pe_id: num_nodes - args.num_hbms,
        })
    }
}

impl Iterator for PeIdGen {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pe_id < self.max_pe_id {
            let pe_id = self.pe_id;
            self.pe_id += 1;
            Some((pe_id / self.num_rows, pe_id % self.num_rows))
        } else {
            None
        }
    }
}

#[derive(Debug, Parser)]
#[command(about = "Build a platform file based around a 2D fabric")]
struct Args {
    #[arg(long, default_value = "platform.yaml")]
    out: PathBuf,

    #[arg(long, default_value_t = DEFAULT_PE_NUM_ACTIVE_REQUESTS)]
    pe_active_requests: usize,

    #[arg(long, default_value_t = DEFAULT_ADDRESS_SPACE_ACCESS_BYTES)]
    pe_lsu_access_bytes: usize,

    #[arg(long, default_value_t = DEFAULT_PE_SRAM_BYTES)]
    pe_sram_bytes: u64,

    #[arg(long, default_value_t = DEFAULT_PE_ADDS_PER_TICK)]
    pe_adds_per_tick: f64,

    #[arg(long, default_value_t = DEFAULT_PE_MULS_PER_TICK)]
    pe_muls_per_tick: f64,

    #[arg(long, default_value_t = DEFAULT_PE_COMPARES_PER_TICK)]
    pe_compares_per_tick: f64,

    /// Matrix MACs per tick with an FP32 accumulator, each counted as two
    /// FLOPs.
    #[arg(long, default_value_t = DEFAULT_PE_MATRIX_MACS_PER_TICK)]
    pe_matrix_macs_per_tick: f64,

    #[arg(long, default_value_t = DEFAULT_PE_OVERHEAD_SIZE_BYTES)]
    pe_overhead_size_bytes: usize,

    #[arg(long, value_enum, default_value_t = FabricKind::Functional)]
    fabric_model: FabricKind,

    #[arg(long, value_enum, default_value_t = DEFAULT_FABRIC_ROUTING)]
    fabric_routing: FabricRoutingAlgorithm,

    #[arg(long, default_value_t = 2)]
    num_columns: usize,

    #[arg(long, default_value_t = 2)]
    num_rows: usize,

    #[arg(long, default_value_t = 2)]
    num_hbms: usize,

    #[arg(long, default_value_t = DEFAULT_HBM_SIZE_BYTES)]
    hbm_base: usize,

    #[arg(long, default_value_t = DEFAULT_HBM_SIZE_BYTES)]
    hbm_size: usize,

    #[arg(long, default_value_t = 0)]
    l1_kib: usize,

    #[arg(long, default_value_t = 32)]
    l1_bytes_per_tick: usize,

    #[arg(long, default_value_t = 4)]
    l1_num_ways: usize,

    #[arg(long, default_value_t = 5)]
    l1_latency: usize,

    #[arg(long, default_value_t = 0)]
    l2_kib: usize,

    #[arg(long, default_value_t = 32)]
    l2_bytes_per_tick: usize,

    #[arg(long, default_value_t = 8)]
    l2_num_ways: usize,

    #[arg(long, default_value_t = 20)]
    l2_latency: usize,

    #[arg(long, default_value_t = false)]
    use_coherency_managers: bool,
}

impl Args {
    fn validate(&self) -> Result<(), String> {
        if self.use_coherency_managers
            && (self.l1_kib == 0 || self.l2_kib != 0 || self.num_hbms == 0)
        {
            return Err("Coherency requires L1 caches, at least one HBM, and no L2 cache (hierarchical coherence is unsupported)".into());
        }

        if self.l2_kib != 0 && self.l1_kib == 0 {
            return Err("Cannot have an L2 cache without an L1 cache".to_string());
        }

        let num_nodes = self.num_columns * self.num_rows;
        if self.num_hbms > num_nodes {
            return Err(format!(
                "num-hbms ({}) cannot exceed number of fabric nodes ({num_nodes})",
                self.num_hbms
            ));
        }

        Ok(())
    }
}

fn create_name(prefix: &str, column: usize, row: usize) -> String {
    format!("{prefix}_{column}_{row}")
}
