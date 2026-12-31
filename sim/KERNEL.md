# The fluid step

What `src/kernel.rs` computes, why, and where it stops being right. The code
is the reference for the details.

## What is stepped

The shallow-water equations over columns: each column has a depth `h` (an
integer count of 2^-17 m), each face between two columns a velocity `u`
(`f32`, m/s). Depths sit in cells and velocities on faces, which is the
staggered grid of Stelling and Duinmeijer (2003).

One step of `dt` over cells of `dx`, in this order:

1. **Surface.** `eta = floor + h`. A column full to its ceiling shows a head
   instead: `ceiling + (h - room) K` (see Ceilings).
2. **Velocity.** For each face, with `bed` the higher of its two floors:
   - carried momentum: upwind differences of `u`, weighted by the last step's
     fluxes over the face's mean depth;
   - push: `g dt / dx (max(eta_a, bed) - max(eta_b, bed))`;
   - drag, implicit: divide by `1 + dt (g |u| / (C^2 h) + 3 nu / h^2)`. `C` is
     the Chezy coefficient and `nu` the viscosity, so water, honey and lava
     differ by two numbers;
   - settling: water slower than 0.15 m/s that nothing speeds up loses
     `settle` of its speed a second. It is not physical. It is what lets a
     pond come to rest in half a minute.
3. **Flux.** `q = trunc(depth_upwind u dt / dx)`, an integer.
4. **Limit.** A column asked for more than it holds gives each face the same
   share of what it asked.
5. **Move.** Each `q` leaves one column and enters the other.

## Why amounts are exact

Step 5 subtracts and adds the same integer, so a step cannot create or lose
fluid whatever the floats did. Between two tiles the face has one owner and
the other tile copies its flux. No column goes below zero: the share is
rounded down with a margin of 1e-6, more than the rounding of the four
products. `World::balance` adds up everything there is and is zero after every
operation. The tests check that throughout.

Motion is not bit-exact between machines, by choice. A server decides and
clients follow.

## Why still water stays still

Both surfaces of a face are measured from the same `bed`. For a level surface
the push is exactly zero over any ground, and a dry column above the water
does not pull on it.

## Stability

- Gravity waves move at `sqrt(g h)`. The step is stable while they cross less
  than about 0.7 of a cell. The flow depth used for fluxes is therefore held to
  `reach = dx^2 / (4 g dt^2)`, where they cross half a cell. **Deeper water
  keeps its true depth and level, but long waves on it move as if it were
  `reach` deep.** With 0.5 m cells at 30 steps a second that is 5.7 m. Raise
  the rate or the cell size to raise it.
- Speeds are held to half a cell a step: 7.5 m/s at the defaults.

## Ground that goes round

A world has the plane and any number of balls (`src/grid.rs`). The columns of
a ball run out from its middle and are laid out on the six faces of a cube
around it, each cut by equal angles. The rows are the same as on the plane, so
the row loops are too. What differs is told in three places:

- **Which square is beside which** (`Grid::beyond`). The faces are turned so
  that a right or far side always meets a left or near one, as on the plane, so
  every face between two squares has one owner. Where two sides of one kind
  meet, the rows run the other way (a `Joint`). A cube's corner has three
  squares instead of four, and its quad of the surface is a triangle.
- **How wide a column is** (`Grid::stretch`). Columns near a face's side are up
  to 1.4 times narrower one way. The step has its constants for each axis and
  square, so waves keep their speed.
- **How strongly it pulls**, a ball each.

What is left out, and what that costs:

- The same depth over any column is the same amount, though columns at a face's
  side cover less ground. A lake that runs from a side to a middle would stand
  up to 1.4 times lower there than its volume says. No fluid is made or lost.
- Columns do not get wider with height. That is 1% for each hundredth of the
  radius.
- Every angle between two rows is taken for a right one. It is one in the
  middle of a face and along its middle lines, and 120 degrees at a cube's
  corner. A flood that starts on a corner is 14 to 20 m out where it is 16 m
  everywhere else (`tests/ball.rs`). Still water is level everywhere.

An area of a ball is given by its middle and the way its first side runs
(`Area::Round`), so whoever makes a body needs to know nothing of faces.

## Ceilings

A full column has no free surface. Its head rises by `K` for each unit above
its room (a Preissmann slot), with `K = reach / room`, the stiffest value the
step carries. Two basins joined by a flooded tunnel level out. The price is
that the tunnel holds `head / K` more than its room. There is no suction, so a
siphon over a crest does not run.

## Several floors

A column with caves or bridges has several spans. `src/tile.rs` sorts them
into sheets of at most one span a column, so the row loops stay simple. Faces
between spans of different sheets are links: the same expressions without
carried momentum.

## Solids in the fluid

`World::displace` takes what floats, stands or lies in the fluid as columns
with a bottom and a top (`src/world/displace.rs`). A column it covers shows
`floor + h + s`, where `s` is how deep the solid stands there. So the fluid
runs out from under it until the surfaces agree, and the level elsewhere rises
by the solid's volume. Nothing is added to the accounts. A solid that moves
raises the surface ahead of it and lowers it behind, which is its wave.

`s` is measured from the mean level of the fluid around the solid, not from
the columns it covers. Their own surface contains `s`, and a solid measured
from it would hold up its own level in a pond that has drained. The price is
that a long ship on a swell is as deep at the bow as at the stern.

So a solid follows the waves it makes itself, a step late, which would feed
them. The columns under it therefore push with the surface they are about to
have: a step of their last change ahead (`kernel::raise`), and less of it the
deeper the water is, from 0.4 of `reach` on. From two thirds of it a step could
not carry all of that, and water under a solid at rest would churn. It holds
back only how fast they fill and empty, not a current that passes. What floats
reads the pressure that is really under it (`World::sample`), so it gets the
push the water gives, and a crate and its waves come to rest.

It is not a wall: fluid flows through the columns a solid fills to the bottom
as soon as they hold any. A gate or a dam belongs to the ground.

## Endless bodies

One (`Supply::Endless`) keeps its level whatever is taken or added, and what it
gave is what it owes.

- **Its edge.** A tile beside one at rest lets its waves out (`Step::away`): the
  face moves as fast as a wave of that height would, so none comes back. Any
  other face at rest is a wall until the drop is `disturb`, and waves would run
  to and fro between such walls for minutes. A wave higher than `swell` (0.1 m)
  makes the next square a tile, so it runs on in full until it is that low. A
  picture has the front of a big wave, and not the ripples behind it.
- **Coming to rest.** A tile whose water stood within a quarter of `swell` of
  the level for a second is part of the body again.

## What is kept of the ground

Asking the ground for a column can cost its owner much more than a step does, so
a world asks once (`src/world/known.rs`).

- It keeps the columns of the last squares that it asked for, at most 1024 of
  them, each with the ring around it.
- `World::dug`, `World::terrain_changed` and `World::ground_changed` say where the
  ground is another. Only the columns there are asked for again, and
  `World::ground_changed` takes many changes at once: a square that several of
  them touch is read once.
- `World::ahead` names the squares that the next steps are likely to need, near a
  solid or where a sea is asked for, and `Ahead::read` reads them without the
  world. Who shares a world behind a lock reads before taking it, so nothing waits
  for the ground.

## Seas

A sea (`Supply::Sea`) is an endless body of any size, all of the plane
or of a ball included. Making one reads no ground, and it costs nothing until
something comes to it (`src/world/sea.rs`).

- **What is in the world of it.** A square is looked at when a place, a solid
  or a tile beside it asks, and rests in the world from then on. One that is as
  the sea was made and that nothing came to for 512 steps is let go.
  `World::sample` answers for the others without looking: the ground there is
  not known, so its floor is infinitely deep. The next steps look for caves
  where it was asked, so the first answer about a cave may be the sea's, and
  the later ones are right.
- **Caves under it** hold its water only where they are open to it. A place under
  the level is the sea's when a way through open space, all of it under the
  level, leads from there to ground of the sea that is open to the sky. Every
  other place is dry as the world begins (`src/world/hollow.rs`), and stays dry
  until fluid runs in. That is found once for a cave, when something first comes
  to it, by going along the cave and no farther. A cave in more than 4096 squares
  is taken to be open somewhere, whichever end is looked at first. To read the
  ground of a hollow square takes milliseconds, so it is read beside the steps
  (`World::ahead`), for as long as whoever does that has time, and a step waits
  for none of it.
- **Edits of the ground** go through `World::dug`, with the heights between which
  it changed. What they open below the level is dry at first when the sea was
  not there, and a mine under the sea stays dry until something joins them. What
  each square was before is kept, and a search along a cave goes by that, so a
  cave that is opened is dry behind the opening until the water gets there, seen
  or not. Once it is full its squares rest as the sea's own. A cave that is
  walled off keeps its water. Of a column that was dug or filled from bottom to top
  nothing tells whether it was wet. It is taken to be as the nearest that is
  sure. Ground that was only not known before goes through
  `World::terrain_changed`, and the sea is there as if it always had been.
- **Where its area ends** over ground below its level it would run out for ever.
  `World::rim` names the squares its side goes through, and `World::side_at` what
  is there: whoever makes a lake asks first. One that ground holds runs out only
  where that is dug away. What lies still of it makes up for what ran out: a
  small lake that is all in motion goes down as any water does.
- **What a save has of it** is the sea itself and what is not as it was made,
  with the dry places of squares that were dug: a flooded cave that rests is 70
  bytes. Caves nobody changed are found again.
- **What is drawn of it.** Whoever draws a sea draws all of it, so its water is
  not in the triangles of `World::patches`. `World::changes` tells column by
  column how much higher or lower the sea is in a tile and where there is none
  (`src/world/shown.rs`). Water is the sea's surface while it stands within 2 m
  of the level and nothing is between them; beyond that it falls, and is in the
  triangles. The room under a sea's bed is told too: an eye there is not in it.
  A dry cave near who looks (`World::see`) is told without anything of it in the
  world.

## Mixtures

A column stores its whole depth and, for each fluid other than the sheet's
own, how much of the depth it is. A flux takes each fluid in proportion, split
into integers that add up: row by row between columns (`kernel::parts`), one by
one through links (`src/mix.rs`). Fluids mix evenly: oil does not rise
to the top.

## Foam

Foam is a share from 0 to 1 a column, for the picture only: nothing in the
step reads it. It travels with the flow (upwind), loses 0.4 of itself a second,
and is made in two places: where fluid drops 1.5 cells or more onto a column, by how much
lands, and where flows run into each other or slow down sharply, as in a
hydraulic jump. A pond that sways makes none. It moves every second step, twice
as far.

## Gas in the air

A fluid that is a gas is in the air and not on the ground (`air/`). Air itself has no
account: a gas is an exact amount in it, in the same integers as a liquid, and one m3
is one at the pressure of the air.

- Only where there is gas or fire does the world keep a brick of 8 x 8 x 8 m. Its cells
  are 1 m. A wall is thinner, so each is cut into 4 x 4 x 4 parts of a bit, and the open
  parts that hang together are a pocket. Two rooms beside each other share cells and no
  pocket. Panes and doors shut what lies on both sides of them, however thin.
- Ten steps a second. What drives the air: warmth, how heavy its gases are, the wind in
  the open. The wind is asked for in the middle of each brick at each step, so a gust
  passes from one to the next. A pressure solve over the links between pockets keeps as much coming in as
  goes out, to 0.3 L/s a pocket or 48 rounds. A link of a small area slows the flow as an
  opening does.
- What a pocket holds moves in whole units along its links, so amounts are exact. The
  shares are floats.
- A brick whose air is slower than 3 cm/s for 3 s sleeps. A room full of gas costs
  nothing until a door moves, and gas in the open until the wind there changes by 0.5 m/s.
- Under the sky gas fades: two thirds go with the wind in a minute near the ground, in
  12 s high over it. That is entered as `thinned`. Under a roof none does.
- At most 96 bricks. Past them gas goes with the wind instead of spreading on.
- Two rooms with a warm one behind an open door exchange their air at the rate that is
  known for doorways (`tests/air.rs`).
- What fills in a place that held gas pushes it to the pockets beside. What has no room
  is entered as `buried`.

`World::saved_brick` and `World::put_brick` are to the air what `saved` and `put_squares`
are to the ground. A brick over ground that is not known waits for it.

A step costs 0.3 to 0.8 ms for a house of a few rooms, and 8.5 ms for 36 m2 of burning oil
with its smoke in the open (one thread of a cloud Xeon, 28 December 2026).

## Fire

A fire is at a square metre of a liquid that burns, or in a cubic metre of a gas that does
(`world/fire.rs`). It takes fuel, gives the gas its fluid turns into, warm, and goes over
to what burns beside it. It grows where there is air and dies where the air is more than a
third something else: a fire in a shut room puts itself out. The fuel is entered as burnt
and the smoke as made, so the balance stays zero though one fluid became another.

## Rest

- A tile sleeps after a second in which no face carried `still` or more.
- A shut face wakes a tile when it has a drop of `wake` **and** the flow that
  drop would settle at is worth stepping. The drop alone is not enough: a film
  on a slope always has one.
- Fluid thinner than `film` soaks into the ground, unless the pool beside it
  reaches it. Without that, films creep down rough hills and nothing sleeps.
- A tile with a solid in it sleeps as a tile. It wakes when the solid moved by
  more than `wake`.
- `Settings::most_tiles` bounds how many tiles move at once, so a flood cannot
  take all memory. At the bound (`World::is_full`) fluid stands at the edge of
  the last tiles instead of making new ones, and what is poured on a dry square
  is given back. Nothing is lost, and it spreads on when tiles rest or dry up.
- A tile that stands level becomes part of a body: a level, an amount and one
  byte a column. A body exchanges fluid with the moving tiles beside it, and a
  drop of `disturb` makes a tile of its next square.

## Saving

`World::saved` gives what is not as the bodies were made, a square at a time;
`World::changed_squares` tells which those are and when each last changed.
`World::restore` puts it in an empty world.

- Amounts come back to the last unit, and the balance with them.
- Speeds are kept in steps of 1/256 m/s, and floors in steps of 8 mm: a floor
  only says which span of a column the fluid is in. The ground must be there
  before the fluid is, so a square over ground that is not known waits.
- A square that is again as its body made it is not saved.
- A dam break goes on from a save at most 7 mm from the one that was not saved,
  0.16 mm on average, and ends within 0.02 mm of it (`tests/save.rs`).
- Bytes that are not a saved world are refused (`None`), and never a panic.

## Following another world

A player's world steps by itself and is put right by what the server's is
(`world/follow.rs`).

- `World::stirred` names the squares that may have changed since the last call,
  and those in motion. It costs what moves.
- `World::put_squares` makes squares what they are there, and `World::stand`
  brings a body to its level there. A body then holds what its own squares do
  below that level, so its amount and its level always agree. What that adds or
  takes is entered as given: the balance stays zero.
- A square put in motion goes on from its speeds and from the tiles beside it,
  as after `restore`. Neither call wakes anything: what moves there is told too.
- `World::off` says how far a square is from what it is there, in metres.
- One that comes late is at once the same, 3 cm off at most two seconds after a
  dam break it is told nothing more of, and the same to a millimetre once the
  water rests (`tests/follow.rs`).

## Measured

`cargo run --release --example throughput`, one thread of a 2.3 GHz Xeon cloud
machine, 23 December 2026, best of five runs, alternating with the version
before (foam in every step, and mixed fluxes split column by column):

| Case | M column-steps/s | 100,000 columns at 30 Hz | Before |
|---|---|---|---|
| Dam break | 86 | 3.5% of a core | 3.9% |
| Still water, before it sleeps | 86 | 3.5% | 3.9% |
| A third of it over flooded caves | 63 | 4.8% | 5.2% |
| Two fluids in every column | 67 | 4.5% | 5.5% |

For a saved game a moving square takes 11 us to copy and 9 us to write, as 5.4 kB;
with two fluids in every column 13 us to write, as 8.7 kB (25 December 2026).
To take one in that another world tells of takes 0.11 ms, most of it to read the
ground again; 0.15 ms over a flooded cave.

Other work on the machine slows single runs by up to a third. Ground that goes
round costs the plane nothing: four runs before and after it, taking turns, are
both from 83 to 87 for a dam break (25 December 2026).

Dam break against the exact solution after 4 s, area of the error in m^2
(`tests/dam_break.rs`):

| Cells | 1 m | 0.5 m | 0.25 m |
|---|---|---|---|
| Onto 0.1 m of water | 0.580 | 0.405 | 0.243 |
| Onto dry ground | 0.744 | 0.515 | 0.336 |

Waves in a closed basin without drag never gain energy, and lose about 94% of
it in 22 minutes (`tests/energy.rs`).
