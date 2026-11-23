//! Ridge: a 3D landscape with one mountain ridge per CPU thread, ported from `reference/RidgeTheme.pde`. The
//! front edge is live; every 100 ms it is frozen into a new row that scrolls back into the fog, so the terrain
//! behind it is the last ~15 s of history. A translucent sea rises with RAM use.

mod camera;
mod draw;
mod terrain;

use crate::canvas::Canvas;
use crate::theme::{Frame, Theme};
use terrain::Terrain;

/// The Ridge theme.
#[derive(Debug, Default)]
pub struct RidgeTheme {
    /// Built on the first frame, when the machine's layout is known.
    terrain: Option<Terrain>,
}

impl Theme for RidgeTheme {
    fn id(&self) -> &'static str {
        "ridge"
    }

    fn name(&self) -> &'static str {
        "Ridge"
    }

    fn stop(&mut self) {
        self.terrain = None;
    }

    fn legend(&self) -> String {
        String::from("height = thread load · sea level = RAM")
    }

    fn draw(&mut self, frame: &Frame<'_>, canvas: &mut Canvas<'_>) {
        if !self.terrain.as_ref().is_some_and(|t| t.matches(frame.topology)) {
            self.terrain = Some(Terrain::new(frame.topology));
        }
        let Some(terrain) = self.terrain.as_mut() else {
            return;
        };
        // The history has a different length in the small overlay window.
        terrain.set_compact(frame.compact);
        for _ in 0..frame.ticks {
            terrain.update(frame.snapshot);
        }
        terrain.refresh_live();
        draw::draw(terrain, frame.topology, canvas, frame.paused, frame.compact);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{FixedMeasure, Scene};
    use crate::snapshot::Snapshot;
    use crate::topology::{CoreId, Topology};

    #[test]
    fn the_theme_builds_its_terrain_on_the_first_frame_and_drops_it_on_stop() {
        let cores: Vec<CoreId> = (0..4)
            .map(|i| CoreId {
                package: 0,
                core: i / 2,
            })
            .collect();
        let topology = Topology::from_cores(&cores, "x");
        let mut snapshot = Snapshot::empty(4);
        snapshot.usage = vec![0.8; 4];
        let mut theme = RidgeTheme::default();
        let (mut scene, mut measure) = (Scene::default(), FixedMeasure);
        let mut run = |theme: &mut RidgeTheme, ticks, compact| {
            let frame = Frame {
                topology: &topology,
                snapshot: &snapshot,
                compact,
                ticks,
                paused: false,
            };
            theme.draw(&frame, &mut Canvas::new(&mut scene, &mut measure, 820.0, 820.0));
            scene.mesh_vertex_count(true)
        };
        assert!(run(&mut theme, 3, false) > 0);
        assert!(theme.terrain.is_some());
        // Switching to the compact window changes the number of rows, and so the number of triangles.
        let normal = run(&mut theme, 1, false);
        let compact = run(&mut theme, 1, true);
        assert!(compact < normal);
        assert_eq!(theme.id(), "ridge");
        assert!(theme.legend().contains("sea level = RAM"));
        theme.stop();
        assert!(theme.terrain.is_none());
    }
}
