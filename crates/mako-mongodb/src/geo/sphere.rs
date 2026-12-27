//! Spherical predicates over GeoJSON primitives. Multi-geometries and
//! collections are flattened during parsing. S2 cells include the boundary
//! around a point even on a polygon's open edges.
use s2rst::s1::Angle;
use s2rst::s2::{edge_distances, polyline::Polyline, Cap, Cell, CellId, Point, Polygon, Region};
use std::f64::consts::PI;

pub(super) enum Part {
    Point(Point),
    Line(Polyline),
    Area { polygon: Box<Polygon>, strict: bool },
}

impl Part {
    fn hits_point(&self, point: Point) -> bool {
        match self {
            Self::Point(p) => CellId::from_point(p) == CellId::from_point(&point),
            Self::Line(line) => {
                let cell = Cell::from_point(point);
                // An equatorial arc coincides with a row of cell edges.
                // The reference assigns its interior to the northern side,
                // including when the arc crosses longitude 180. Each vertex
                // still matches the leaf that owns it.
                if point.z() == 0.
                    && cell.center().z() < 0.
                    && line.iter().all(|vertex| vertex.z() == 0.)
                {
                    return line
                        .iter()
                        .any(|vertex| CellId::from_point(vertex) == cell.id());
                }
                line.intersects_cell(&cell)
            }
            Self::Area { polygon, .. } => {
                // A point just outside the polygon belongs to the boundary
                // if its projection falls in the same leaf cell. Adjacent
                // closed cells may touch along an entire edge.
                polygon.contains_point(&point)
                    || CellId::from_point(&polygon.project_to_boundary(point))
                        == CellId::from_point(&point)
            }
        }
    }

    pub(super) fn contains(&self, item: &Self) -> bool {
        let Self::Area { polygon, .. } = self else {
            return false;
        };
        match item {
            Self::Point(point) => self.hits_point(*point),
            Self::Line(line) => polygon.clone().contains_polyline(line),
            Self::Area { polygon: other, .. } => polygon.contains_polygon(other),
        }
    }

    pub(super) fn intersects(&self, item: &Self) -> bool {
        match (self, item) {
            (Self::Point(p), other) | (other, Self::Point(p)) => other.hits_point(*p),
            (Self::Line(a), Self::Line(b)) => a.intersects(b),
            (Self::Area { polygon, strict }, Self::Line(line))
            | (Self::Line(line), Self::Area { polygon, strict }) => {
                if *strict {
                    // A strict-winding ring also intersects lines touching
                    // its boundary, in either direction.
                    let ring = polygon.loop_at(0);
                    let mut boundary = ring.vertices().to_vec();
                    boundary.push(ring.vertex(0));
                    Polyline::new(boundary).intersects(line)
                        || polygon.contains_point(&line.vertex(0))
                } else {
                    !polygon.clone().intersect_with_polyline(line).is_empty()
                }
            }
            (Self::Area { polygon: a, .. }, Self::Area { polygon: b, .. }) => {
                a.intersects_polygon(b)
            }
        }
    }

    pub(super) fn inside_cap(&self, center: Point, radius: f64) -> bool {
        if radius >= PI {
            return true;
        }
        // A cap wider than a hemisphere need not contain the arc between
        // two interior points. Check the nearest point to its antipode.
        match self {
            Self::Point(p) => Cap::from_center_angle(center, Angle::from_radians(radius))
                .intersects_cell(&Cell::from_point(*p)),
            Self::Line(line) => line.vertices_vec().windows(2).all(|edge| {
                edge_distances::distance_from_segment(-center, edge[0], edge[1]).radians()
                    >= PI - radius
            }),
            Self::Area { polygon, .. } => polygon.get_distance(-center).radians() >= PI - radius,
        }
    }
}
