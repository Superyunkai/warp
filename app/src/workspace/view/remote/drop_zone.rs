use warpui::elements::Point;
use warpui::event::DispatchedEvent;
use warpui::geometry::rect::RectF;
use warpui::geometry::vector::Vector2F;
use warpui::{
    AfterLayoutContext, AppContext, Element, Event, EventContext, LayoutContext, PaintContext,
    SizeConstraint,
};

use super::{Action, files};

pub(super) struct DropZone(pub Box<dyn Element>);
impl Element for DropZone {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        ctx: &mut LayoutContext,
        app: &AppContext,
    ) -> Vector2F {
        self.0.layout(constraint, ctx, app)
    }
    fn after_layout(&mut self, ctx: &mut AfterLayoutContext, app: &AppContext) {
        self.0.after_layout(ctx, app);
    }
    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, app: &AppContext) {
        self.0.paint(origin, ctx, app);
    }
    fn size(&self) -> Option<Vector2F> {
        self.0.size()
    }
    fn origin(&self) -> Option<Point> {
        self.0.origin()
    }
    fn bounds(&self) -> Option<RectF> {
        self.0.bounds()
    }
    fn dispatch_event(
        &mut self,
        event: &DispatchedEvent,
        ctx: &mut EventContext,
        app: &AppContext,
    ) -> bool {
        if let Some(z) = self.z_index()
            && let Some(Event::DragAndDropFiles { paths, location }) = event.at_z_index(z, ctx)
            && self
                .bounds()
                .is_some_and(|rect| rect.contains_point(*location))
        {
            ctx.dispatch_typed_action(Action::File(files::Action::Drop(paths.to_vec())));
            return true;
        }
        self.0.dispatch_event(event, ctx, app)
    }
}
