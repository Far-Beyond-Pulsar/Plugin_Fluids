# Fluids

Water, lava and other liquids that flow over whatever ground a level has, smoke and other gases that fill its
rooms, and the fires between the two: one fluid world and the gameplay components. The clouds of the sky are water
of the same accounts (`pulsar_air`).

## Getting started

The [fluids guide](https://pulsarnative.com/docs/guides/game-dev/fluids) walks through it.

1. Open your project in the Pulsar editor.
2. In the level editor's Create menu, add a **Pond**, **Fluid Spring**, **Fluid Drain** or **Fluid Fire**.
3. Play the level and dig, pour or pump to see it flow.

## What you need

- [Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native). The plugin comes with its source (`plugins/vendor/fluids`), so there is nothing else to download. It is on by default. To turn it off for a project, add `"pulsar.fluids" = false` under `[plugins]` in the project's `Pulsar.toml`.
- Ground to hold the fluid: voxel terrain or fixed physics colliders.
- Optional: the water plugin draws the surface (without it the fluid is there but unseen), the fog plugin draws smoke and flames, and the lights plugin lights walls with them.

## Components

| Component | What it does |
|---|---|
| Fluid Body | A pond, a lake, a sea: fluid standing at the object's height over whatever ground is in a box under it. With a gas, the open air in the box is full of it |
| Fluid Port | A spring, a drain, or a pump to the object it names, at a steady rate: also a chimney, a leak, or a fan that airs a room; or the rain that falls around, while the clouds over it rain |
| Fluid Container | A bucket or a tank. Scripts call `fill_from`, `fill_from_air`, `pour_at`, `pour_into`, `fill_from_clouds`, `pour_into_clouds`, `litres`, `litres_of`, `room`, `contents`, `fluid_number`, `fluid_text`. Raises `filled`, `poured`, `full` and `empty` on its object |
| Fluid Sensor | Raises `submerged` and `surfaced` on its object, and `gas_came` and `gas_left` with the gas's name. Scripts call `is_submerged`, `metres_under`, `fluid`, `flow`, and for the air there `gas`, `gas_share`, `warmth`; for either `share_of`, `fluid_number`, `fluid_text` |
| Fluid Fire | Keeps what burns around it alight: oil on the ground, methane in the air. Scripts call `ignite_at`, `put_out_at` |

A port on an object with a container, or aimed at one, uses the container and
not the ground there. Every method that moves fluid returns the litres that
really moved, at once.

The ground is whatever `pulsar_solids` says is solid: voxel terrains and fixed
physics colliders today. A wall or a window thinner than a column of fluid holds it too. A pond over ground that is still loading waits for it.

Whatever floats or swims asks the engine's `pulsar_liquids`, which names no
plugin. This one answers for its fluid world: how deep a point is, how the fluid
there flows and what it weighs, caves included. It is
told in turn what stands in the fluid and makes room for it (`World::displace`):
the level rises by what a crate pushes aside, and a boat makes waves.

## Gas and fire

Smoke, steam, poison, methane and fog are fluids as water is: the same ports let them out
and take them in, a container holds them, and every litre is accounted for. In the
place of a name "air" is any gas.

Gas is where the level lets it be. It fills a room, goes under a door's lintel to the next,
and leaves by a broken window while fresh air comes in below. A wall or a window of any
thickness holds it (`SolidSource::panels`), and so does a door: whatever moves and is solid
shuts what it stands in, and the gas goes on when it no longer does. The wind of the
scene (`pulsar_air`) blows it along outside and through open rooms, on planets too, and
harder where a gust passes: the gust that bends the grass takes the smoke over it along.

Oil and methane burn, and turn into smoke. A fire warms the air, so its smoke rises,
and it goes out where its smoke leaves it nothing to breathe. Its flames light what is
around them, and what stands in between throws a shadow. Its smoke shades the ground
from the sun, out to 256 m from the camera.

How a gas looks is finer than the half metre it is worked out at: wisps tear it apart, go
where it goes and take nothing from it. A fluid file says how much (`look.wisps`, 0 to 1).

None of it needs a GPU: a server without one has the same smoke.

What it does not do:

- A door holds gas, not water.
- Water that fills a room does not push the gas out of it: what has no room left is lost, and accounted as `buried`.
- A thin wall that leans more than 20 degrees may leak.
- There are at most 96 blocks of 8 m with gas at a time. Past them it goes with the wind.

## Rules of a level

World Settings > Fluids says how the fluids of a level behave (`fluids_component::rules`). Four presets set all of it
at once, and each rule can be changed after:

| Preset | For |
|---|---|
| Survival | Finite fluid that flows, half a metre a column. What a level has that says nothing |
| Blocky | Drawn as blocks, a metre a column, and no puddle soaks away |
| Realistic | A quarter of a metre a column, 60 steps a second, and what lies in the open dries up by 5 mm a day |
| Scenery | Nothing flows and nothing runs out. The fluid world takes no step, and a bucket is filled and a boat floats as before |

The rules: shown as blocks, whether fluids flow, whether lakes run out, how wide a column is, steps a second, how fast
fluid dries up and soaks into the ground, how much of the clouds' rain falls, and whether a saved game keeps where
fluid went. They can change while the level plays. With another column width the fluid world is made again: what
containers hold stays, and what flowed goes back to where the level has it.

Saving fluid in chosen parts of a level only is not in it: it is all or none.

## Who may take what

**Takes** on a Fluid Container names what goes into it, by fluid or by tag ("water, drinkable"). What it does not take
stays where it was, whether a script, a pump or a leak brings it. A script reads it from the litres that a fill returns.

After every change a container tells its object `filled` or `poured`, with the fluid and the litres; then `full` or
`empty` where it is. A game that taxes or converts what is collected listens to `filled` and moves its share on.

## A game's own fluids

A fluid of a game's own is a `.fluid` file in its project, beside the plugin's own: water, lava,
oil, honey, steam, smoke, poison and the rest. The file says all there is to it: liquid or gas, how heavy, how
thick, what it looks like, how it burns and into what. New > Fluid in the file drawer makes one, and opening it
shows each value with what it does and how far it goes. What a file leaves out is as water has it. Its name is
the file's.

Wherever a component or a script asks for a fluid it takes the name of a built-in one or such a file
(`fluids_component::fluids`). A level that names one ships it, and what that one burns into; one that only a
script names has to be in the level or in a component of it too. A saved game and a server name it by its file,
so it is the same fluid in the next version of the game, whatever was added in between.

A file also carries what only the game knows of its fluid: **tags** ("drinkable", "toxic") and
**values** (how much it heals, what a trader pays). Scripts ask a container or a sensor for them:
`litres_of` and `share_of` take a fluid or a tag, `fluid_number` and `fluid_text` the name of a value.

A saved file shows at once, also in a level that is playing. Only a gas cannot become a liquid, or the other way
round, while the program runs.

## Seas and lakes

A level's sea is whatever `pulsar_liquids` says lies still there: a water volume,
on the plane or round a planet, without end or bounded to a box. The session takes it
over by itself, with no component of this plugin in the level
(`fluids_component::seas`). It costs nothing until something comes to it, however
large it is (`sim/KERNEL.md`). From then on:

- a canal dug to it fills, and so does a pit once something joins them;
- a mine under it, or inland and deeper than it is high, stays dry until it is
  opened;
- a boat, or anything that falls in, makes waves that run out into it, and a fast one leaves white water;
- a port or a bucket takes from it, and its level stays.

A cave below its level has its water only if it is open to it: a way through the cave,
all of it below the level, leads to ground that the sea lies on under the open sky.
Every other cave is dry, also one whose mouth is on land. This is found when something
first comes near a cave, so it costs nothing for the rest of a planet. Swimming,
floating, buckets, the picture and the fog under water all follow the same answer.
Dig from the sea into a dry cave and it runs full; wall off a flooded one and it stays
full. A cave larger than about a square kilometre counts as open to the sea without
being searched to its end. While a level is only edited, no fluid world runs, so caves
look flooded in the editor until it plays.

A level with a sea and no
ground at all has no waves in it, and things float in it as before.

A lake or a pool (a bounded water volume) is a sea that ends at the sides of its box,
so the box has to reach into the shore or the walls all around. Where it ends over
ground below the water, or over none, the water would run out into the level for ever:
such a lake stays as it was placed, without waves, and things float in it. So does one
of more than 4 km each way. A lake keeps its level as long as part of it lies still; a
small one that is all in motion runs out through a channel dug to it. A pond that is to
hold just what is in it is a Fluid Body.

## On planets

A planet is anything that pulls toward its own middle (`pulsar_gravity`) and says
that it is solid ground all round (`SolidSource::ball`): a voxel planet today. A
place belongs to the planet that pulls there, and to the level where none does.
Every component works there as elsewhere: "up" is out of the planet's middle, and
a Fluid Body's box lies on its ground.

On a planet the fluid is in the planet's own frame (`fluids_component::globes`,
`sim/KERNEL.md`). So one that flies and turns takes its lakes along, and what
the water does there is what it would do on a planet that stands still. A Fluid
Body on a planet that moves has to be a child of it, or the planet leaves it
behind.

What it lies on is the planet's own ground, and what other sources have standing
there (`SolidSource::columns_around`). Physics colliders don't follow a parent
object, so walls of them hold water only on a planet that stands still.

Not in it: the flow a sensor reads is without the planet's own motion; columns
near an edge of the cube they are laid out on are up to 1.4 times narrower, and a
flood that starts there runs up to an eighth less far.

## Saving it

What is not as the level made it is saved with the game, kept by a server that
keeps its world, and there again when a player comes back to a level: water on
its way, where it settled, how full a pond is, the gas in the rooms, the fires, and what containers hold. A pond
nobody touched is not in a save, however large.

Before a save the session writes the fluid into the scene
(`fluids_component::kept`): objects named "Fluid state", each with a
`FluidStateComponent` for 4 x 4 squares and the air over them, of which only those that changed are
written again. A container's contents are in its own component, so they go
wherever its object goes. The next session begins with the fluid of the save,
and each Fluid Body takes back the one that was made from the same values. One
that the level has elsewhere by then, or with another size, is full again.

It is a frame or two after the level before the water and the gas are there, when physics
has made the ground it lies on.

## With other players

In a multiplayer game the server decides where the fluid is and what is in a
container, and every player sees the same, also one who joins later. Fluid moves
where an event runs on the server; a method that moves it fails on a player's
machine.

Every machine simulates all of it, so it runs as smoothly for a player as for
the server. The server only says how its own stands
(`fluids_component::online`), a square of 32 x 32 columns or a body at a time:
one that changed for the first time or came to rest at once, one that goes on
moving again every half second, or as often as 64 KB a second to each player
allow. Gas and fire are told of likewise, a block of 8 m at a time, up to 32 KB a second.
A player's machine takes that in where it shows, and puts back what moved
there and not on the server. A lake nobody touched is never spoken of.

With 88 squares in motion, 22,500 m2 of flood, a player who heard of the dam
break 4 steps late had the same surface 20 seconds later within 8 mm.

What fluid lies on must be the same for everyone: a wall that comes down needs a
Replication component. A server that has one zone of a larger world tells of no
fluid yet.

## Drawing it

After its steps the fluid thread makes triangles of the surface, a few for
water at rest and two a column where it moves, and only of the squares that
changed. The session puts them in the scene as one `LiveSurface` a fluid
(`helio_water_api::live`), and the water plugin draws those as it draws a
river. The fluids know no renderer: without the water plugin they are there,
unseen, and a headless session makes no picture.

Every corner of the triangles carries what the solver knows there: the depth,
the flow, how fast it rises, and its foam. The picture uses them so that it
moves at the frame rate of the game and not at the 30 steps a second of the
world, so that ripples run with the flow, and so that foam goes where the water
takes it.

Where the ground drops away the surface leaves the lip at the speed of the flow
and falls in an arc, with a front, a back and an end. Foam comes from where a
fall lands and where flows meet, and fades. A wall under water steeper than
about 56 degrees counts as a drop. The surface itself is drawn from above only,
as the water plugin's rivers are. There is no spray in the air.

Smoke, steam and flames go to the fog plugin in the same way, as `LiveMedium`s
(`helio_fog_api`): what the air is at points half a metre apart, in blocks of 8 m,
of which only those that changed are made again (`component/src/smoke.rs`). From
one cubic metre to the next it is even, as far as the two are open to each other,
so smoke is not seen through a wall. What a gas looks like is in
`fluids::gas_look`. A flame stands over what burns, up to two metres and a half, and
under a ceiling. Methane is as clear as air. A block takes a tenth of a
millisecond on the fluid thread while its gas moves, ten times a second (one
thread of a cloud Xeon, 28 December 2026), and nothing once it is still.

The light the flames give goes to the lights plugin, as `LiveLight`s (`helio_light_api`):
one a block, as bright as what glows in it less what the smoke around it keeps, from
the middle of that and as wide. Flames near each other are one where there would be
more than 32.

A liquid gives light by itself where its file says so (`look.glow`): lava does, and a slime
or a potion of the game's own may. The water plugin draws it brighter the deeper it is.
`look.crust` is how much of that light dark plates keep that cool on it: they drift with it and
break up where it flows. What is left lights the scene as discs that lie in the surface and shine up
(`fluids_component::lights`), one a block or fewer, 32 at most.

The level setting "Show Fluids As Blocks" (World Settings, Fluids) shows the
same fluid as blocks: flat tops at eighths of a cell and upright sides. Nothing
in the simulation changes.

While a level is edited nothing is simulated: every body is shown at rest, flat over
its whole box, and the ground hides what lies under it (`fluids_component::at_rest`).

## License

MPL-2.0, as the rest of Pulsar (`LICENSE`).

## For developers

Pulsar-Native vendors this repository as a git submodule at `plugins/vendor/fluids`. It builds only inside a Pulsar-Native checkout. [How Pulsar fits together](https://github.com/Far-Beyond-Pulsar/Pulsar-Native/blob/main/ARCHITECTURE.md) explains the engine, the renderer and the plugins on one page. The [developer page](https://pulsarnative.com/docs/engine-dev/gameplay/fluids) says how the plugin works.

### Design

Every fluid is a rest shape plus the difference from it. A pond nobody touched
is a level and an amount, and costs nothing. Where a player digs, pours or
pumps, the world makes tiles of columns that flow, and folds them back when
they settle. Every interaction is one operation, `World::transfer`: move an
exact amount between two ends and return what really moved.

### Running beside the game

A play session has one fluid world while any fluid component or sea is in play, on a
thread of its own at 30 steps a second. The game thread hands over what changed
each frame and never waits for a step, except when a script moves fluid: that
waits for the step or the picture under way, at most. A body in fluid or right over it
waits for the step, on the physics thread, and never for the picture; one with no fluid
under it is told so without waiting. The next level starts without this
one's water; a container that outlives the level keeps what it holds.

### State

Phase F1 (pond and bucket) is built and was tried in the editor on an RTX 3060, in a
mesh and in a voxel level. Phase F2 (looks right) is built. Phase F3 (whole world) is built: fluids are
saved with a game, players see the server's, and planets, seas and lakes have them. Phase F4 (air and weather)
is built: one wind, and clouds that are collected, made and rained out. Phase F5 (gas and fire) is built.
Phase F6 (a game's own) is built: its fluids, the rules of a level and the events.

### Build and test

From the root of Pulsar-Native:

```
cargo test --release -p fluids_sim
cargo run --release -p fluids_sim --example throughput     what a step costs
cargo run --release -p fluids_sim --example surface        what the triangles cost
just test-crate fluids_plugin
cargo test -p installed_plugins --test fluids          with physics and a Blueprint
cargo test -p installed_plugins --test fluids_gas      smoke in a building with a door and a window
cargo test -p installed_plugins --test fluids_saved    saved games, levels left, a kept world
cargo test -p installed_plugins --test fluids_online   a server and its players, one who joins late
cargo test -p installed_plugins --test fluids_own      a game's own fluid, from its file to its package
cargo test -p installed_plugins --test fluids_render   the picture, on any GPU
```
