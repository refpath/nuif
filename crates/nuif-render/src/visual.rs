use super::{
    Color, DrawCommand, RasterImage, RenderError, blend_pixel, ceil_coordinate, channel,
    color_is_finite, command_rect_is_valid, floor_coordinate, scale_rect,
};
use nuif_core::{
    CornerRadii, Edges, EntityId, StrokeAlign, VisualProperties, resolve_corner_radii,
};
use nuif_layout::Rect;

const MAX_LAYER_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) struct Rotation {
    cos: f64,
    sin: f64,
    x: f64,
    y: f64,
}

impl Rotation {
    pub(super) const IDENTITY: Self = Self {
        cos: 1.0,
        sin: 0.0,
        x: 0.0,
        y: 0.0,
    };

    fn around(self, degrees: f64, rect: Rect) -> Self {
        if degrees == 0.0 {
            return self;
        }
        let (sin, cos) = match degrees {
            90.0 => (1.0, 0.0),
            -90.0 => (-1.0, 0.0),
            180.0 => (0.0, -1.0),
            _ => degrees.to_radians().sin_cos(),
        };
        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;
        let (x, y) = self.point(cx * (1.0 - cos) + cy * sin, cy * (1.0 - cos) - cx * sin);
        Self {
            cos: self.cos * cos - self.sin * sin,
            sin: self.sin * cos + self.cos * sin,
            x,
            y,
        }
    }

    pub(super) fn is_identity(self) -> bool {
        self.cos.to_bits() == 1.0_f64.to_bits() && self.sin == 0.0 && self.x == 0.0 && self.y == 0.0
    }

    pub(super) fn point(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.cos * x - self.sin * y + self.x,
            self.sin * x + self.cos * y + self.y,
        )
    }

    pub(super) fn unrotate(self, x: f64, y: f64) -> (f64, f64) {
        let x = x - self.x;
        let y = y - self.y;
        (self.cos * x + self.sin * y, -self.sin * x + self.cos * y)
    }

    pub(super) fn bounds(self, rect: Rect) -> Rect {
        if self.is_identity() {
            return rect;
        }
        let mut points = [
            self.point(rect.x, rect.y),
            self.point(rect.x + rect.width, rect.y),
            self.point(rect.x, rect.y + rect.height),
            self.point(rect.x + rect.width, rect.y + rect.height),
        ];
        points.sort_unstable_by(|left, right| left.0.total_cmp(&right.0));
        let x = points[0].0;
        let width = points[3].0 - x;
        points.sort_unstable_by(|left, right| left.1.total_cmp(&right.1));
        let y = points[0].1;
        Rect {
            x,
            y,
            width,
            height: points[3].1 - y,
        }
    }

    fn is_valid(self) -> bool {
        [self.cos, self.sin, self.x, self.y]
            .into_iter()
            .all(f64::is_finite)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub(super) rect: Rect,
    horizontal: CornerRadii,
    vertical: CornerRadii,
    ellipse: bool,
}

impl Shape {
    pub(super) fn new(rect: Rect, radii: CornerRadii, ellipse: bool) -> Self {
        let radii = resolve_corner_radii(radii, rect.width, rect.height);
        Self {
            rect,
            horizontal: radii,
            vertical: radii,
            ellipse,
        }
    }

    fn offset(self, edges: Edges, factor: f64) -> Self {
        let (top, right, bottom, left) = (
            edges.top * factor,
            edges.right * factor,
            edges.bottom * factor,
            edges.left * factor,
        );
        let rect = Rect {
            x: self.rect.x - left,
            y: self.rect.y - top,
            width: self.rect.width + left + right,
            height: self.rect.height + top + bottom,
        };
        let corner = |radius: f64, offset: f64| {
            if radius == 0.0 {
                0.0
            } else {
                (radius + offset).max(0.0)
            }
        };
        let h = self.horizontal;
        let v = self.vertical;
        let horizontal = CornerRadii {
            top_left: corner(h.top_left, left),
            top_right: corner(h.top_right, right),
            bottom_right: corner(h.bottom_right, right),
            bottom_left: corner(h.bottom_left, left),
        };
        let vertical = CornerRadii {
            top_left: corner(v.top_left, top),
            top_right: corner(v.top_right, top),
            bottom_right: corner(v.bottom_right, bottom),
            bottom_left: corner(v.bottom_left, bottom),
        };
        Self {
            rect,
            horizontal,
            vertical,
            ellipse: self.ellipse,
        }
    }

    fn contains(self, x: f64, y: f64) -> bool {
        let Rect { width, height, .. } = self.rect;
        let x = x - self.rect.x;
        let y = y - self.rect.y;
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return false;
        }
        if self.ellipse {
            return (x * 2.0 / width - 1.0).powi(2) + (y * 2.0 / height - 1.0).powi(2) <= 1.0;
        }
        let h = self.horizontal;
        let v = self.vertical;
        for (dx, dy, rx, ry) in [
            (x, y, h.top_left, v.top_left),
            (width - x, y, h.top_right, v.top_right),
            (width - x, height - y, h.bottom_right, v.bottom_right),
            (x, height - y, h.bottom_left, v.bottom_left),
        ] {
            if dx < rx && dy < ry && ((rx - dx) / rx).powi(2) + ((ry - dy) / ry).powi(2) > 1.0 {
                return false;
            }
        }
        true
    }

    pub(super) fn coverage(self, inner: Option<Self>, rotation: Rotation, x: u32, y: u32) -> u8 {
        let mut samples = 0_u16;
        for dy in [0.125, 0.375, 0.625, 0.875] {
            for dx in [0.125, 0.375, 0.625, 0.875] {
                let (x, y) = rotation.unrotate(f64::from(x) + dx, f64::from(y) + dy);
                if self.contains(x, y) && inner.is_none_or(|inner| !inner.contains(x, y)) {
                    samples += 1;
                }
            }
        }
        u8::try_from((samples * 255 + 8) / 16).expect("at most sixteen samples per pixel")
    }

    pub(super) fn paint(
        self,
        inner: Option<Self>,
        rotation: Rotation,
        image: &mut RasterImage,
        color: Color,
    ) {
        let mut pixel = [
            channel(color.red),
            channel(color.green),
            channel(color.blue),
            channel(color.alpha),
        ];
        let alpha = pixel[3];
        let bounds = rotation.bounds(self.rect);
        for (x, y) in pixels_in(image, bounds) {
            pixel[3] = multiply_alpha(alpha, self.coverage(inner, rotation, x, y));
            blend_pixel(image, x, y, pixel);
        }
    }
}

pub(super) fn pixels_in(
    image: &RasterImage,
    rect: Rect,
) -> impl Iterator<Item = (u32, u32)> + use<> {
    let x =
        floor_coordinate(rect.x, image.width)..ceil_coordinate(rect.x + rect.width, image.width);
    let y =
        floor_coordinate(rect.y, image.height)..ceil_coordinate(rect.y + rect.height, image.height);
    y.flat_map(move |y| x.clone().map(move |x| (x, y)))
}

pub(super) fn multiply_alpha(a: u8, b: u8) -> u8 {
    u8::try_from((u16::from(a) * u16::from(b) + 127) / 255).expect("alpha product remains in range")
}

struct Layer {
    entity: EntityId,
    shape: Shape,
    visual: VisualProperties,
    rotation: Rotation,
    group: Option<RasterImage>,
    clip: Option<RasterImage>,
}

pub(super) struct Layers {
    stack: Vec<Layer>,
    bytes: usize,
    scale: f64,
}

impl Layers {
    pub(super) fn new(scale: f64) -> Self {
        Self {
            stack: Vec::new(),
            bytes: 0,
            scale,
        }
    }

    pub(super) fn rotation(&self) -> Rotation {
        self.stack
            .last()
            .map_or(Rotation::IDENTITY, |layer| layer.rotation)
    }

    pub(super) fn box_shape(&self, entity: EntityId) -> Option<Shape> {
        let layer = self.stack.last()?;
        (layer.entity == entity && !layer.visual.corner_radius.is_zero()).then_some(layer.shape)
    }

    pub(super) fn target<'a>(&'a mut self, image: &'a mut RasterImage) -> &'a mut RasterImage {
        for layer in self.stack.iter_mut().rev() {
            if let Some(clip) = &mut layer.clip {
                return clip;
            }
            if let Some(group) = &mut layer.group {
                return group;
            }
        }
        image
    }

    fn allocate(
        &mut self,
        image: &RasterImage,
        entity: EntityId,
    ) -> Result<RasterImage, RenderError> {
        let len = image.rgba.len();
        if self.bytes.saturating_add(len) > MAX_LAYER_BYTES {
            return Err(RenderError::LayerResourceLimit {
                entity,
                limit: MAX_LAYER_BYTES,
            });
        }
        self.bytes += len;
        Ok(RasterImage {
            width: image.width,
            height: image.height,
            rgba: vec![0; len],
        })
    }

    pub(super) fn apply(
        &mut self,
        image: &mut RasterImage,
        command: &DrawCommand,
    ) -> Result<bool, RenderError> {
        match command {
            DrawCommand::BeginVisual {
                entity,
                rect,
                visual,
                ellipse,
            } => {
                let entity = *entity;
                let rect = scale_rect(*rect, self.scale);
                let rotation = self.rotation().around(visual.rotation, rect);
                if !rotation.is_valid() {
                    return Err(RenderError::InvalidScene { entity });
                }
                let r = visual.corner_radius;
                let radii = CornerRadii {
                    top_left: r.top_left * self.scale,
                    top_right: r.top_right * self.scale,
                    bottom_right: r.bottom_right * self.scale,
                    bottom_left: r.bottom_left * self.scale,
                };
                let group = if visual.opacity < 1.0 {
                    Some(self.allocate(image, entity)?)
                } else {
                    None
                };
                self.stack.push(Layer {
                    entity,
                    shape: Shape::new(rect, radii, *ellipse),
                    visual: **visual,
                    rotation,
                    group,
                    clip: None,
                });
            }
            DrawCommand::ClipChildren { entity } => {
                let entity = *entity;
                let layer = self.stack.last().filter(|layer| {
                    layer.entity == entity && layer.visual.clip_content && layer.clip.is_none()
                });
                if layer.is_none() {
                    return Err(RenderError::InvalidScene { entity });
                }
                let clip = self.allocate(image, entity)?;
                self.stack.last_mut().expect("validated clip scope").clip = Some(clip);
            }
            DrawCommand::EndVisual { entity } => {
                let entity = *entity;
                let mut layer = self
                    .stack
                    .pop()
                    .filter(|layer| layer.entity == entity)
                    .ok_or(RenderError::InvalidScene { entity })?;
                if layer.visual.clip_content != layer.clip.is_some() {
                    return Err(RenderError::InvalidScene { entity });
                }
                let scale = self.scale;
                self.bytes -= layer.clip.as_ref().map_or(0, |clip| clip.rgba.len())
                    + layer.group.as_ref().map_or(0, |group| group.rgba.len());
                let parent = self.target(image);
                let destination = layer.group.as_mut().unwrap_or(&mut *parent);
                if let Some(clip) = &layer.clip {
                    composite(destination, clip, 255, Some((layer.shape, layer.rotation)));
                }
                if let Some(stroke) = layer.visual.stroke {
                    let widths = stroke.sides.unwrap_or(Edges {
                        top: stroke.width,
                        right: stroke.width,
                        bottom: stroke.width,
                        left: stroke.width,
                    });
                    if widths != Edges::default() {
                        let outside = match stroke.align {
                            StrokeAlign::Inside => 0.0,
                            StrokeAlign::Center => 0.5,
                            StrokeAlign::Outside => 1.0,
                        };
                        layer.shape.offset(widths, outside * scale).paint(
                            Some(layer.shape.offset(widths, (outside - 1.0) * scale)),
                            layer.rotation,
                            destination,
                            stroke.color.into(),
                        );
                    }
                }
                if let Some(group) = &layer.group {
                    composite(parent, group, opacity_byte(layer.visual.opacity), None);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn finish(&self) -> Result<(), RenderError> {
        self.stack.last().map_or(Ok(()), |layer| {
            Err(RenderError::InvalidScene {
                entity: layer.entity,
            })
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "validated opacity is in the unit interval"
)]
fn opacity_byte(value: f64) -> u8 {
    channel(value as f32)
}

pub(super) fn is_valid(rect: Rect, visual: VisualProperties, scale: f32) -> bool {
    let radii = visual.corner_radius;
    command_rect_is_valid(rect, scale)
        && (0.0..=1.0).contains(&visual.opacity)
        && visual.rotation > -180.0
        && visual.rotation <= 180.0
        && [
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
        .into_iter()
        .all(|radius| radius >= 0.0 && (radius * f64::from(scale)).is_finite())
        && visual.visible
        && visual.stroke.is_none_or(|stroke| {
            let edges = stroke.sides.unwrap_or_default();
            [
                stroke.width,
                edges.top,
                edges.right,
                edges.bottom,
                edges.left,
            ]
            .into_iter()
            .all(|width| width >= 0.0 && (2.0 * width * f64::from(scale)).is_finite())
                && color_is_finite(stroke.color.into())
        })
}

fn composite(
    destination: &mut RasterImage,
    source: &RasterImage,
    opacity: u8,
    clip: Option<(Shape, Rotation)>,
) {
    let bounds = clip.map_or(
        Rect {
            x: 0.0,
            y: 0.0,
            width: f64::from(destination.width),
            height: f64::from(destination.height),
        },
        |(shape, rotation)| rotation.bounds(shape.rect),
    );
    for (x, y) in pixels_in(destination, bounds) {
        let index = (y as usize * source.width as usize + x as usize) * 4;
        let mut pixel: [u8; 4] = source.rgba[index..index + 4]
            .try_into()
            .expect("RGBA pixel");
        if pixel[3] != 0 {
            let alpha = clip.map_or(opacity, |(shape, rotation)| {
                multiply_alpha(opacity, shape.coverage(None, rotation, x, y))
            });
            pixel[3] = multiply_alpha(pixel[3], alpha);
            blend_pixel(destination, x, y, pixel);
        }
    }
}
