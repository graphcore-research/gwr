// Copyright (c) 2023 Graphcore Ltd. All rights reserved.

//! Perform arbitration between a number of interfaces.
//!
//! # Ports
//!
//! This component has the following ports:
//!  - N [input ports](gwr_engine::port::InPort): `rx[i]` for `i in [0, N-1]`
//!  - One [output port](gwr_engine::port::OutPort): `tx`

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use gwr_engine::engine::Engine;
use gwr_engine::executor::Spawner;
use gwr_engine::port::{InPort, OutPort, PortStateResult};
use gwr_engine::time::clock::Clock;
use gwr_engine::traits::{Runnable, SimObject};
use gwr_engine::types::SimResult;
use gwr_model_builder::{EntityDisplay, EntityGet};
use gwr_track::entity::Entity;
use gwr_track::trace;
use gwr_track::tracker::aka::Aka;

use crate::signal::Signal;
use crate::{connect_tx, take_option};

pub mod policy;

#[derive(Default)]
struct ArbiterSharedState<T> {
    input_values: RefCell<Vec<Option<T>>>,
    arbiter_event: Signal,
    waiting_put: Vec<Signal>,
}

impl<T> ArbiterSharedState<T> {
    fn new(capacity: usize) -> Self {
        Self {
            input_values: RefCell::new((0..capacity).map(|_| None).collect()),
            arbiter_event: Signal::default(),
            waiting_put: (0..capacity).map(|_| Signal::default()).collect(),
        }
    }
}

pub trait Arbitrate<T>
where
    T: SimObject,
{
    fn arbitrate(
        &mut self,
        entity: &Rc<Entity>,
        input_values: &mut [Option<T>],
    ) -> Option<(usize, T)>;
}

#[derive(EntityGet, EntityDisplay)]
pub struct Arbiter<T>
where
    T: SimObject,
{
    entity: Rc<Entity>,
    rx: RefCell<Vec<Option<InPort<T>>>>,
    tx: RefCell<Option<OutPort<T>>>,
    policy: RefCell<Option<Box<dyn Arbitrate<T>>>>,
    shared_state: Rc<ArbiterSharedState<T>>,
    spawner: Spawner,
}

impl<T> Arbiter<T>
where
    T: SimObject,
{
    pub fn new_and_register_with_renames(
        engine: &Engine,
        clock: &Clock,
        parent: &Rc<Entity>,
        name: &str,
        aka: Option<&Aka>,
        num_rx: usize,
        policy: Box<dyn Arbitrate<T>>,
    ) -> Rc<Self> {
        let spawner = engine.spawner();
        let entity = Rc::new(Entity::new(parent, name));
        let shared_state = Rc::new(ArbiterSharedState::new(num_rx));
        let rx = (0..num_rx)
            .map(|i| {
                Some(InPort::new_with_renames(
                    engine,
                    clock,
                    &entity,
                    &format!("rx_{i}"),
                    aka,
                ))
            })
            .collect();
        let tx = OutPort::new_with_renames(&entity, "tx", aka);
        let rc_self = Rc::new(Self {
            entity,
            rx: RefCell::new(rx),
            tx: RefCell::new(Some(tx)),
            policy: RefCell::new(Some(policy)),
            shared_state,
            spawner,
        });
        engine.register(rc_self.clone());
        rc_self
    }

    pub fn new_and_register(
        engine: &Engine,
        clock: &Clock,
        parent: &Rc<Entity>,
        name: &str,
        num_rx: usize,
        policy: Box<dyn Arbitrate<T>>,
    ) -> Rc<Self> {
        Self::new_and_register_with_renames(engine, clock, parent, name, None, num_rx, policy)
    }

    pub fn connect_port_tx(&self, port_state: PortStateResult<T>) -> SimResult {
        connect_tx!(self.tx, connect ; port_state)
    }

    pub fn port_rx_i(&self, i: usize) -> PortStateResult<T> {
        self.rx.borrow()[i].as_ref().unwrap().state()
    }
}

#[async_trait(?Send)]
impl<T> Runnable for Arbiter<T>
where
    T: SimObject,
{
    async fn run(&self) -> SimResult {
        // Start running the handlers for each input
        for (i, mut rx) in self.rx.borrow_mut().drain(..).enumerate() {
            let entity = self.entity.clone();
            let rx = rx.take().unwrap();
            let shared_state = self.shared_state.clone();
            self.spawner
                .spawn(async move { run_input(entity, rx, i, shared_state).await });
        }

        let mut tx = take_option!(self.tx);
        let mut policy = take_option!(self.policy);

        // Drive the output
        loop {
            let grant = policy.arbitrate(
                &self.entity,
                &mut self.shared_state.input_values.borrow_mut(),
            );
            let Some((input, value)) = grant else {
                trace!(self.entity ; "arb wait");
                self.shared_state.arbiter_event.wait().await;
                continue;
            };
            trace!(self.entity ; "grant {}: {}", input, value.id());
            self.shared_state.waiting_put[input].notify();
            self.entity.track_exit(value.id());
            tx.put(value)?.await;
        }
    }
}

async fn run_input<T: SimObject>(
    entity: Rc<Entity>,
    mut rx: InPort<T>,
    input_idx: usize,
    shared_state: Rc<ArbiterSharedState<T>>,
) -> SimResult {
    loop {
        let value = rx.get()?.await;
        entity.track_enter(value.id());

        // Check if this input needs to wait for the previous value to be
        // handled
        if shared_state.input_values.borrow()[input_idx].is_some() {
            shared_state.waiting_put[input_idx].wait().await;
        }

        // Set the value for this input
        shared_state.input_values.borrow_mut()[input_idx] = Some(value);

        // Wake up the arbiter if it has paused on an event
        shared_state.arbiter_event.notify();
    }
}
