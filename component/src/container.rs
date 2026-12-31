//! Buckets, tanks and bottles: fluid carried outside the ground.

use std::collections::BTreeMap;

use engine_class_derive::{engine_class, world_component};
use fluids_sim::{Amount, Contents, FluidId, Place};
use glam::Vec3;
use pulsar_air::clouds;
use pulsar_class::replication::has_authority;
use pulsar_scenedb::{Entity, World, component_methods};

use crate::findings::{Limit, MOST_LITRES};
use crate::fluids::{self, FluidName};
use crate::session::{FluidLink, InFluid, Not, Scene};
use crate::simulation::{Point, Reading, Thing};

/// Holds fluid. Scripts fill it and pour it out, and ports on its object, or
/// aimed at it, use it instead of the ground. It keeps what it holds wherever
/// it goes, and in a saved game.
#[engine_class(category = "Fluids", clone, debug, serialize, deserialize)]
#[category("Container", category_color = "#3BA7D9")]
#[serde(default)]
pub struct FluidContainerComponent {
    #[property(category = "Container")]
    pub enabled: bool,
    #[property(min = 0.0, max = 1000000.0, step = 1.0, category = "Container")]
    pub capacity_litres: f32,
    /// What it holds when play begins.
    #[property(min = 0.0, max = 1000000.0, step = 1.0, category = "Container")]
    pub start_litres: f32,
    /// The fluid it starts with: water, oil, honey, lava, or a gas: smoke,
    /// steam, poison, methane or fog. A litre of gas is one at the pressure
    /// of the air.
    #[property(category = "Container")]
    pub fluid: FluidName,
    /// What goes into it: fluids by their names, files or tags, with commas
    /// between them: "water, drinkable". Empty: any.
    #[property(category = "Container")]
    pub takes: String,
    /// Metres around a point it scoops from and pours over.
    #[property(min = 0.0, max = 50.0, step = 0.1, category = "Container")]
    pub mouth_radius: f32,
    /// What it holds now, by the fluid's name, in the fluid world's own units
    /// ([`Amount`]). None before play: it holds what it starts with. The
    /// session writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holds: Option<BTreeMap<String, i64>>,
}

impl Default for FluidContainerComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            capacity_litres: 10.0,
            start_litres: 0.0,
            fluid: fluids::DEFAULT.into(),
            takes: String::new(),
            mouth_radius: 0.5,
            holds: None,
        }
    }
}

fn litres(litres: f32) -> Amount {
    Amount::from_litres(f64::from(litres.max(0.0)))
}

#[world_component]
impl FluidContainerComponent {}

impl FluidContainerComponent {
    pub(crate) fn hold(&mut self, contents: &Contents) {
        let parts = contents.parts();
        self.holds = Some(
            parts
                .map(|(fluid, amount)| (fluids::reference(fluid), amount.0))
                .collect(),
        );
    }

    fn holds(&self) -> Result<Contents, String> {
        let Some(holds) = &self.holds else {
            return Ok(Contents::of(fluids::named(&self.fluid)?, litres(self.start_litres)));
        };
        let mut contents = Contents::default();
        for (fluid, amount) in holds {
            contents.add(fluids::known(fluid), Amount((*amount).max(0)));
        }
        Ok(contents)
    }
}

impl InFluid for FluidContainerComponent {
    fn limits(&self) -> Vec<Limit> {
        vec![
            ("capacity_litres", self.capacity_litres, 0.0, MOST_LITRES),
            ("start_litres", self.start_litres, 0.0, MOST_LITRES),
            ("mouth_radius", self.mouth_radius, 0.0, 50.0),
        ]
    }

    fn thing(&self, scene: &mut Scene<'_>) -> Result<Thing, Not> {
        Ok(Thing::Container {
            owner: scene.owner,
            capacity: litres(self.capacity_litres),
            takes: self.takes.clone(),
            holds: self.holds()?,
        })
    }
}

/// The ground at a point of the scene, as wide as the container's mouth, or
/// the air there for one of these gases.
fn at(world: &World, container: Entity, point: Vec3, gas: Option<Option<FluidId>>) -> Result<Point, String> {
    let component = world
        .get::<FluidContainerComponent>(container)
        .ok_or("the object has no fluid container")?;
    if !point.is_finite() {
        return Err("the point is not a place".into());
    }
    let place = Place {
        at: FluidLink::of(world, container)?.globes().spot(point.as_dvec3()),
        radius: f64::from(component.mouth_radius),
    };
    Ok(match gas {
        Some(gas) => Point::Air(place, gas),
        None => Point::Ground(place),
    })
}

/// The room in the container for what clouds have, or what of that it holds:
/// both in litres.
fn cloud_water(world: &World, container: Entity, point: Vec3) -> Result<(f64, f64), String> {
    if !has_authority(world) {
        return Err("only the server moves fluid: do it in an event that runs on the server".into());
    }
    if !point.is_finite() {
        return Err("the point is not a place".into());
    }
    let (capacity, contents) = held(world, container)?;
    let water = fluids::named(fluids::DEFAULT)?;
    if contents
        .parts()
        .any(|(fluid, amount)| fluid != water && !amount.is_zero())
    {
        return Err("only water comes from clouds and makes them".into());
    }
    let holds = contents.total();
    Ok(((capacity - holds).litres().max(0.0), holds.litres()))
}

fn moved(contents: Contents) -> f64 {
    contents.total().litres()
}

fn held(world: &World, container: Entity) -> Result<(Amount, Contents), String> {
    match FluidLink::of(world, container)?.reading(container) {
        Some(Reading::Container { capacity, contents }) => Ok((capacity, contents)),
        _ => Err("the fluid container is not in play".into()),
    }
}

#[component_methods]
impl FluidContainerComponent {
    /// Fills from the fluid at `point`, up to `litres`. Returns the litres
    /// that moved: fewer when there is less there, or less room.
    #[world_method(category = "Fluids")]
    fn fill_from(world: &mut World, entity: Entity, point: Vec3, litres: f64) -> Result<f64, String> {
        let from = at(world, entity, point, None)?;
        FluidLink::of(world, entity)?
            .transfer(from, Point::Container(entity), Amount::from_litres(litres))
            .map(moved)
    }

    /// Fills from the air around `point`, up to `litres` of the gas of this
    /// name, or with "air" of any. Returns the litres that moved.
    #[world_method(category = "Fluids")]
    fn fill_from_air(world: &mut World, entity: Entity, point: Vec3, gas: String, litres: f64) -> Result<f64, String> {
        let gas = fluids::gas(&gas).ok_or_else(|| format!("no gas is called \"{gas}\""))?;
        let from = at(world, entity, point, Some(gas))?;
        FluidLink::of(world, entity)?
            .transfer(from, Point::Container(entity), Amount::from_litres(litres))
            .map(moved)
    }

    /// Pours up to `litres` out over the ground at `point`, or when it holds
    /// mostly gas lets that out into the air there. Returns the litres that
    /// moved.
    #[world_method(category = "Fluids")]
    fn pour_at(world: &mut World, entity: Entity, point: Vec3, litres: f64) -> Result<f64, String> {
        let main = held(world, entity)?.1.main();
        let gas = main.filter(|main| fluids::is_gas(*main)).map(Some);
        let to = at(world, entity, point, gas)?;
        FluidLink::of(world, entity)?
            .transfer(Point::Container(entity), to, Amount::from_litres(litres))
            .map(moved)
    }

    /// Collects up to `litres` of water from the clouds `radius` metres around
    /// the place over `point`: they thin. Returns the litres that moved.
    #[world_method(category = "Fluids")]
    fn fill_from_clouds(
        world: &mut World,
        entity: Entity,
        point: Vec3,
        radius: f32,
        litres: f64,
    ) -> Result<f64, String> {
        let (room, _) = cloud_water(world, entity, point)?;
        let (over, radius) = (point.as_dvec3(), f64::from(radius));
        let took = clouds::take(world, over, radius, litres.min(room) / 1000.0) * 1000.0;
        let came = FluidLink::of(world, entity)?.transfer(
            Point::Outside(fluids::named(fluids::DEFAULT)?),
            Point::Container(entity),
            Amount::from_litres(took),
        );
        let got = came.as_ref().map_or(0.0, |came| came.total().litres());
        // What did not fit stays up there.
        clouds::give(world, over, radius, (took - got) / 1000.0);
        came.map(moved)
    }

    /// Lets up to `litres` of water rise to the clouds `radius` metres around
    /// the place over `point`: they grow. Returns the litres that moved.
    #[world_method(category = "Fluids")]
    fn pour_into_clouds(
        world: &mut World,
        entity: Entity,
        point: Vec3,
        radius: f32,
        litres: f64,
    ) -> Result<f64, String> {
        let (_, holds) = cloud_water(world, entity, point)?;
        let (over, radius) = (point.as_dvec3(), f64::from(radius));
        let rose = clouds::give(world, over, radius, litres.min(holds) / 1000.0) * 1000.0;
        let went = FluidLink::of(world, entity)?.transfer(
            Point::Container(entity),
            Point::Outside(fluids::named(fluids::DEFAULT)?),
            Amount::from_litres(rose),
        );
        let gave = went.as_ref().map_or(0.0, |went| went.total().litres());
        clouds::take(world, over, radius, (rose - gave) / 1000.0);
        went.map(moved)
    }

    /// Pours up to `litres` into the container on another object. Returns the
    /// litres that moved.
    #[world_method(category = "Fluids")]
    fn pour_into(world: &mut World, entity: Entity, object: Entity, litres: f64) -> Result<f64, String> {
        FluidLink::of(world, entity)?
            .transfer(
                Point::Container(entity),
                Point::ContainerOf(object),
                Amount::from_litres(litres),
            )
            .map(moved)
    }

    /// The litres it holds.
    #[world_method(pure, category = "Fluids")]
    fn litres(world: &World, entity: Entity) -> Result<f64, String> {
        Ok(moved(held(world, entity)?.1))
    }

    /// The litres it has room for.
    #[world_method(pure, category = "Fluids")]
    fn room(world: &World, entity: Entity) -> Result<f64, String> {
        let (capacity, contents) = held(world, entity)?;
        Ok((capacity - contents.total()).litres().max(0.0))
    }

    /// The name of the fluid it holds most of, or nothing when it is empty.
    #[world_method(pure, category = "Fluids")]
    fn contents(world: &World, entity: Entity) -> Result<String, String> {
        let (_, contents) = held(world, entity)?;
        Ok(contents.main().map_or_else(String::new, fluids::name))
    }

    /// The litres it holds of this fluid, or of any fluid with this tag:
    /// "water", "drinkable".
    #[world_method(pure, category = "Fluids")]
    fn litres_of(world: &World, entity: Entity, fluid_or_tag: String) -> Result<f64, String> {
        let (_, contents) = held(world, entity)?;
        let parts = contents.parts().filter(|(fluid, _)| fluids::is(*fluid, &fluid_or_tag));
        Ok(parts.map(|(_, amount)| amount.litres()).sum())
    }

    /// The number the fluid it holds most of has under this name in its file,
    /// or 0.
    #[world_method(pure, category = "Fluids")]
    fn fluid_number(world: &World, entity: Entity, name: String) -> Result<f64, String> {
        Ok(fluids::number(held(world, entity)?.1.main(), &name))
    }

    /// The text the fluid it holds most of has under this name in its file, or
    /// nothing.
    #[world_method(pure, category = "Fluids")]
    fn fluid_text(world: &World, entity: Entity, name: String) -> Result<String, String> {
        Ok(fluids::text(held(world, entity)?.1.main(), &name))
    }
}
