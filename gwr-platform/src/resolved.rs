// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use gwr_engine::types::{DeviceId, SimError};
use gwr_models::cache::coherency_manager::CoherencyManagerConfig;
use gwr_models::cache::{CacheConfig, CoherenceConfig};
use gwr_models::fabric::FabricConfig;
use gwr_models::fabric::node::FabricRoutingAlgorithm;
use gwr_models::memory::MemoryConfig;
use gwr_models::memory::memory_map::MemoryMap;
use gwr_models::processing_element::ProcessingElementConfig;
use gwr_models::processing_element::address_space::AddressSpace;

use crate::builder::{DEFAULT_CACHE_LINE_SIZE_BYTES, build_address_space};
use crate::connection_id::{CachePortId, ConnectionEndpointId};
use crate::types::{
    CacheSection, FabricKind, FabricSection, MemorySection, PlatformConfig,
    ProcessingElementSection,
};
use crate::{DeviceIds, assign_device_ids};

pub(crate) struct ClockConfigs<'a> {
    pub indices: HashMap<&'a str, usize>,
    pub default: usize,
    pub frequencies: Vec<f64>,
}

impl ClockConfigs<'_> {
    fn index(&self, selection: Option<&str>) -> usize {
        selection.map_or(self.default, |name| self.indices[name])
    }
}

// Pair each effective configuration with its source during validation. This
// transient borrow disappears before any runtime object is instantiated.
pub(crate) struct Configured<'a, S, C> {
    pub section: &'a S,
    pub config: C,
}

pub(crate) struct ModelConfigs<'a> {
    pub processing_elements: Vec<Configured<'a, ProcessingElementSection, ProcessingElementConfig>>,
    pub memories: Vec<Configured<'a, MemorySection, MemoryConfig>>,
    pub caches: Vec<Configured<'a, CacheSection, CacheConfig>>,
    pub fabrics: Vec<Configured<'a, FabricSection, (FabricConfig, FabricRoutingAlgorithm)>>,
}

impl<'a> ModelConfigs<'a> {
    pub fn new(config: &'a PlatformConfig) -> Result<Self, SimError> {
        Ok(Self {
            processing_elements: config
                .processing_elements
                .iter()
                .flatten()
                .map(|section| {
                    Ok(Configured {
                        section,
                        config: section.effective_config(&config.operation_classes)?,
                    })
                })
                .collect::<Result<_, SimError>>()?,
            memories: config
                .memories
                .iter()
                .flatten()
                .map(|section| {
                    Ok(Configured {
                        section,
                        config: section.effective_config()?,
                    })
                })
                .collect::<Result<_, SimError>>()?,
            caches: config
                .caches
                .iter()
                .flatten()
                .map(|section| {
                    Ok(Configured {
                        section,
                        config: section.effective_config()?,
                    })
                })
                .collect::<Result<_, SimError>>()?,
            fabrics: config
                .fabrics
                .iter()
                .flatten()
                .map(|section| {
                    Ok(Configured {
                        section,
                        config: section.effective_config(HashMap::new())?,
                    })
                })
                .collect::<Result<_, SimError>>()?,
        })
    }
}

pub(crate) struct ResolvedPe {
    pub name: String,
    pub clock: usize,
    pub config: ProcessingElementConfig,
    pub device_id: DeviceId,
    pub address_space: Rc<AddressSpace>,
}

pub(crate) struct ResolvedMemory {
    pub name: String,
    pub clock: usize,
    pub config: MemoryConfig,
}

pub(crate) struct ResolvedCache {
    pub name: String,
    pub clock: usize,
    pub config: CacheConfig,
    pub coherence: Option<CoherenceConfig>,
}

pub(crate) struct ResolvedManager {
    pub name: String,
    pub clock: usize,
    pub config: CoherencyManagerConfig,
}

pub(crate) struct ResolvedFabric {
    pub name: String,
    pub clock: usize,
    pub kind: FabricKind,
    pub config: Rc<FabricConfig>,
    pub routing: FabricRoutingAlgorithm,
}

pub(crate) struct ResolvedPlatform {
    pub clock_frequencies: Vec<f64>,
    pub default_clock: usize,
    pub pes: Vec<ResolvedPe>,
    pub memories: Vec<ResolvedMemory>,
    pub caches: Vec<ResolvedCache>,
    pub managers: Vec<ResolvedManager>,
    pub fabrics: Vec<ResolvedFabric>,
    pub connections: Vec<ResolvedConnection>,
    pub device_names_by_id: HashMap<u64, String>,
    pub reachable_memories: Vec<HashSet<DeviceId>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Endpoint {
    Null,
    Pe(usize),
    Memory(usize),
    Cache(usize, CachePortId),
    Manager(usize),
    Fabric(usize, usize),
}

pub(crate) struct ResolvedConnection {
    pub endpoints: [Endpoint; 2],
    pub null_clock: Option<usize>,
}

impl ResolvedPlatform {
    pub fn new(
        config: &PlatformConfig,
        clocks: ClockConfigs<'_>,
        models: ModelConfigs<'_>,
        connections: Vec<[ConnectionEndpointId; 2]>,
    ) -> Result<Self, SimError> {
        let device_ids = assign_device_ids(config)?;
        let memory_maps = resolve_memory_maps(config, &models.memories, &device_ids)?;
        let address_spaces = resolve_address_spaces(config, &memory_maps, &device_ids)?;
        let managers = resolve_managers(config, &clocks, &memory_maps, &device_ids);
        let caches = models
            .caches
            .into_iter()
            .map(|cache| {
                let coherence = cache
                    .section
                    .coherency_managers
                    .as_ref()
                    .map(|names| {
                        let mut map = MemoryMap::new();
                        for name in names {
                            let manager = config
                                .coherency_managers
                                .iter()
                                .flatten()
                                .find(|manager| &manager.name == name)
                                .expect("validated manager");
                            for region in memory_maps[manager.memory_map.as_str()].regions() {
                                map.insert(
                                    region.start,
                                    region.end - region.start + 1,
                                    device_ids[name],
                                )?;
                            }
                        }
                        Ok::<_, SimError>(CoherenceConfig::new(
                            device_ids[&cache.section.name],
                            Rc::new(map),
                        ))
                    })
                    .transpose()?;
                Ok(ResolvedCache {
                    name: cache.section.name.clone(),
                    clock: clocks.index(cache.section.clock.as_deref()),
                    config: cache.config,
                    coherence,
                })
            })
            .collect::<Result<Vec<_>, SimError>>()?;
        let pes = models
            .processing_elements
            .into_iter()
            .map(|pe| ResolvedPe {
                name: pe.section.name.clone(),
                clock: clocks.index(pe.section.clock.as_deref()),
                device_id: device_ids[&pe.section.name],
                address_space: address_spaces[pe.section.address_space.as_str()].clone(),
                config: pe.config,
            })
            .collect();
        let memories = models
            .memories
            .into_iter()
            .map(|memory| ResolvedMemory {
                name: memory.section.name.clone(),
                clock: clocks.index(memory.section.clock.as_deref()),
                config: memory.config,
            })
            .collect();
        let fabrics = models
            .fabrics
            .into_iter()
            .map(|fabric| ResolvedFabric {
                name: fabric.section.name.clone(),
                clock: clocks.index(fabric.section.clock.as_deref()),
                kind: fabric.section.kind,
                config: Rc::new(fabric.config.0),
                routing: fabric.config.1,
            })
            .collect();
        let mut resolved = Self {
            clock_frequencies: clocks.frequencies,
            default_clock: clocks.default,
            pes,
            memories,
            caches,
            managers,
            fabrics,
            connections: Vec::new(),
            device_names_by_id: device_ids
                .iter()
                .map(|(name, id)| (id.0, name.clone()))
                .collect(),
            reachable_memories: Vec::new(),
        };
        resolved.connections = connections
            .into_iter()
            .map(|[left, right]| resolved.connection(&left, &right))
            .collect();
        resolved.resolve_routes(&device_ids)?;
        Ok(resolved)
    }

    fn connection(
        &self,
        left: &ConnectionEndpointId,
        right: &ConnectionEndpointId,
    ) -> ResolvedConnection {
        let endpoints = [self.endpoint(left), self.endpoint(right)];
        let null_clock = match endpoints {
            [Endpoint::Null, Endpoint::Cache(index, _)]
            | [Endpoint::Cache(index, _), Endpoint::Null] => Some(self.caches[index].clock),
            [Endpoint::Null, Endpoint::Fabric(index, _)]
            | [Endpoint::Fabric(index, _), Endpoint::Null] => Some(self.fabrics[index].clock),
            _ => None,
        };
        ResolvedConnection {
            endpoints,
            null_clock,
        }
    }

    fn resolve_routes(&mut self, device_ids: &DeviceIds) -> Result<(), SimError> {
        let topology = Topology::new(self);
        self.reachable_memories = (0..self.pes.len())
            .map(|index| {
                topology
                    .distances(Endpoint::Pe(index), None)
                    .into_keys()
                    .filter_map(|endpoint| match endpoint {
                        Endpoint::Memory(memory_index) => {
                            Some(device_ids[&self.memories[memory_index].name])
                        }
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        for index in 0..self.fabrics.len() {
            let mut best = HashMap::<u64, (usize, Vec<usize>)>::new();
            for port in topology.fabric_ports(index) {
                for (endpoint, distance) in
                    topology.distances(Endpoint::Fabric(index, port), Some(index))
                {
                    let Some(id) = self.device_id(endpoint, device_ids) else {
                        continue;
                    };
                    let entry = best.entry(id.0).or_insert((distance, Vec::new()));
                    if distance < entry.0 {
                        *entry = (distance, Vec::new());
                    }
                    if distance == entry.0 {
                        entry.1.push(port);
                    }
                }
            }
            let ports = best
                .into_iter()
                .map(|(id, (_, mut ports))| {
                    ports.sort_unstable();
                    ports.dedup();
                    (id, ports)
                })
                .collect();
            Rc::get_mut(&mut self.fabrics[index].config)
                .expect("unshared config")
                .set_destination_port_map(ports)?;
        }
        Ok(())
    }

    fn endpoint(&self, endpoint: &ConnectionEndpointId) -> Endpoint {
        match endpoint {
            ConnectionEndpointId::Null => Endpoint::Null,
            ConnectionEndpointId::Pe { name } => Endpoint::Pe(
                self.pes
                    .iter()
                    .position(|pe| &pe.name == name)
                    .expect("validated PE"),
            ),
            ConnectionEndpointId::Mem { name } => Endpoint::Memory(
                self.memories
                    .iter()
                    .position(|memory| &memory.name == name)
                    .expect("validated memory"),
            ),
            ConnectionEndpointId::Cache { name, port } => Endpoint::Cache(
                self.caches
                    .iter()
                    .position(|cache| &cache.name == name)
                    .expect("validated cache"),
                port.expect("resolved cache port"),
            ),
            ConnectionEndpointId::CoherencyManager { name } => Endpoint::Manager(
                self.managers
                    .iter()
                    .position(|manager| &manager.name == name)
                    .expect("validated manager"),
            ),
            ConnectionEndpointId::FabricPort {
                fabric,
                column,
                row,
                port,
            } => {
                let index = self
                    .fabrics
                    .iter()
                    .position(|value| &value.name == fabric)
                    .expect("validated fabric");
                Endpoint::Fabric(
                    index,
                    self.fabrics[index]
                        .config
                        .col_row_port_to_fabric_port_index(*column, *row, *port),
                )
            }
        }
    }

    fn device_id(&self, endpoint: Endpoint, device_ids: &DeviceIds) -> Option<DeviceId> {
        match endpoint {
            Endpoint::Pe(index) => Some(self.pes[index].device_id),
            Endpoint::Memory(index) => device_ids.get(&self.memories[index].name).copied(),
            Endpoint::Manager(index) => device_ids.get(&self.managers[index].name).copied(),
            Endpoint::Cache(index, CachePortId::Mem) => {
                device_ids.get(&self.caches[index].name).copied()
            }
            _ => None,
        }
    }
}

fn resolve_managers(
    config: &PlatformConfig,
    clocks: &ClockConfigs<'_>,
    memory_maps: &HashMap<&str, Rc<MemoryMap>>,
    device_ids: &DeviceIds,
) -> Vec<ResolvedManager> {
    config
        .coherency_managers
        .iter()
        .flatten()
        .map(|section| {
            let mut config = CoherencyManagerConfig::new(
                section
                    .config
                    .line_size_bytes
                    .unwrap_or(DEFAULT_CACHE_LINE_SIZE_BYTES),
                device_ids[&section.name],
                memory_maps[section.memory_map.as_str()].as_ref().clone(),
            );
            if let Some(operations) = section.config.operations_per_tick {
                config = config.with_operations_per_tick(operations);
            }
            ResolvedManager {
                name: section.name.clone(),
                clock: clocks.index(section.clock.as_deref()),
                config,
            }
        })
        .collect::<Vec<_>>()
}

fn resolve_address_spaces<'a>(
    config: &'a PlatformConfig,
    memory_maps: &HashMap<&str, Rc<MemoryMap>>,
    device_ids: &DeviceIds,
) -> Result<HashMap<&'a str, Rc<AddressSpace>>, SimError> {
    config
        .address_spaces
        .iter()
        .map(|section| {
            let address_space = build_address_space(
                section,
                &memory_maps[section.memory_map.as_str()],
                device_ids,
            )
            .map_err(|error| SimError(format!("Address space '{}': {error}", section.name)))?;
            Ok((section.name.as_str(), Rc::new(address_space)))
        })
        .collect()
}

fn resolve_memory_maps<'a>(
    config: &'a PlatformConfig,
    memories: &[Configured<'_, MemorySection, MemoryConfig>],
    device_ids: &DeviceIds,
) -> Result<HashMap<&'a str, Rc<MemoryMap>>, SimError> {
    let memories_by_name = memories
        .iter()
        .map(|memory| (memory.section.name.as_str(), &memory.config))
        .collect::<HashMap<_, _>>();
    config
        .memory_maps
        .iter()
        .map(|section| {
            let mut map = MemoryMap::new();
            for name in &section.devices {
                let range = memories_by_name[name.as_str()].address_range()?;
                map.insert(
                    *range.start(),
                    *range.end() - *range.start() + 1,
                    device_ids[name],
                )?;
            }
            Ok((section.name.as_str(), Rc::new(map)))
        })
        .collect()
}

struct Topology(HashMap<Endpoint, HashSet<Endpoint>>);

impl Topology {
    fn new(platform: &ResolvedPlatform) -> Self {
        let mut edges = HashMap::<_, HashSet<_>>::new();
        for [left, right] in platform
            .connections
            .iter()
            .map(|connection| connection.endpoints)
            .chain((0..platform.caches.len()).map(|index| {
                [
                    Endpoint::Cache(index, CachePortId::Dev),
                    Endpoint::Cache(index, CachePortId::Mem),
                ]
            }))
        {
            if left == Endpoint::Null || right == Endpoint::Null {
                continue;
            }
            edges.entry(left).or_default().insert(right);
            edges.entry(right).or_default().insert(left);
        }
        Self(edges)
    }

    fn distances(
        &self,
        start: Endpoint,
        excluded_fabric: Option<usize>,
    ) -> HashMap<Endpoint, usize> {
        let mut visited = HashMap::from([(start, 0)]);
        let mut queue = VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            let distance = visited[&node] + 1;
            let mut neighbors = self
                .0
                .get(&node)
                .into_iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>();
            if let Endpoint::Fabric(index, _) = node
                && Some(index) != excluded_fabric
            {
                neighbors.extend(
                    self.fabric_ports(index)
                        .map(|port| Endpoint::Fabric(index, port)),
                );
            }
            for neighbor in neighbors {
                if let Entry::Vacant(entry) = visited.entry(neighbor) {
                    entry.insert(distance);
                    queue.push_back(neighbor);
                }
            }
        }
        visited
    }

    fn fabric_ports(&self, fabric: usize) -> impl Iterator<Item = usize> + '_ {
        self.0.keys().filter_map(move |endpoint| match endpoint {
            Endpoint::Fabric(index, port) if *index == fabric => Some(*port),
            _ => None,
        })
    }
}
