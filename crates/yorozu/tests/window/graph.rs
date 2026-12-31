//! The picture of nodes and relationships in a console.

use gpui_kit::{MouseButton, Pixels, Point, point, px, test::TestEventExt as _};
use yorozu::ui::{
    console::{ConsoleTab, View},
    graph::{GraphView, Selection},
};
use yorozu_core::Error;

use super::{
    demo::stores::{GraphServer, RECOMMENDATIONS, Request},
    *,
};

const PURCHASES: &str = "MATCH p = (c:Customer {name: \"Mina Sato\"})-[:BOUGHT]->(:Product)\
                         -[:IN_CATEGORY]->(:Category) RETURN p";

/// Runs a statement, and returns the server, the console, and the picture.
fn show(
    desk: &mut Desk<'_>,
    text: &'static str,
) -> (GraphServer, Entity<ConsoleTab>, Entity<GraphView>) {
    let server = desk.open_recommendations();
    let console = desk.open_console(RECOMMENDATIONS, text);
    desk.press("cmd-enter");
    // The first frame tells the size of the area.
    desk.act(|_, _| {});
    let graph = desk.cx.update(|cx| console.read(cx).graph().cloned());
    (server, console, graph.expect("the result has a graph"))
}

fn count(desk: &mut Desk<'_>, view: &Entity<GraphView>) -> (usize, usize) {
    desk.cx.update(|cx| {
        let graph = view.read(cx).graph();
        (graph.nodes().len(), graph.links().len())
    })
}

fn position(desk: &mut Desk<'_>, view: &Entity<GraphView>, node: usize) -> Point<Pixels> {
    let position = desk.cx.update(|cx| view.read(cx).node_position(node));
    position.expect("the picture has the node")
}

fn selection(desk: &mut Desk<'_>, view: &Entity<GraphView>) -> Option<Selection> {
    desk.cx.update(|cx| view.read(cx).selection())
}

#[gpui_kit::test]
fn a_path_opens_a_picture_with_a_table(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, console, view) = show(&mut desk, PURCHASES);
    assert_eq!(desk.console_results(&console)[0].0, View::Graph);
    let (nodes, links) = count(&mut desk, &view);
    assert!(nodes > 3 && links >= nodes - 1, "{nodes} and {links}");
    // Every node has an element with a name for VoiceOver.
    assert!(desk.console_has(("node", 0_usize)));
    let console_view = console.clone();
    desk.act(|window, cx| {
        console_view.update(cx, |tab, cx| tab.show_view(View::Elements, window, cx));
    });
    assert_eq!(desk.console_table_rows(&console).len(), nodes + links);
}

#[gpui_kit::test]
fn the_pointer_selects_and_moves_a_node(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, _, view) = show(&mut desk, PURCHASES);
    let (first, other) = (position(&mut desk, &view, 0), position(&mut desk, &view, 1));
    let target = first + point(px(24.), px(12.));
    desk.act(|window, cx| window.drag(first, target, cx));
    assert_eq!(selection(&mut desk, &view), Some(Selection::Node(0)));
    // The values of the node take space, and the picture keeps its place.
    let (moved, unchanged) = (position(&mut desk, &view, 0), position(&mut desk, &view, 1));
    assert!((unchanged.x - other.x).abs() < px(1.), "{unchanged:?}");
    let change = moved - first;
    assert!((change.x - px(24.)).abs() < px(1.), "{change:?}");
    assert!((change.y - px(12.)).abs() < px(1.), "{change:?}");
    let has_tree = desk.cx.update(|cx| view.read(cx).tree().is_some());
    assert!(has_tree);
}

#[gpui_kit::test]
fn the_empty_space_moves_the_picture(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, _, view) = show(&mut desk, "MATCH (n:Category) RETURN n");
    let first = position(&mut desk, &view, 0);
    // The point is outside every node, and inside the area.
    let start = first + point(px(0.), px(44.));
    desk.act(|window, cx| window.drag(start, start + point(px(30.), px(-10.)), cx));
    assert_eq!(selection(&mut desk, &view), None);
    let moved = position(&mut desk, &view, 0) - first;
    assert!((moved.x - px(30.)).abs() < px(1.), "{moved:?}");
    assert!((moved.y + px(10.)).abs() < px(1.), "{moved:?}");
}

#[gpui_kit::test]
fn the_buttons_change_the_zoom(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, _, view) = show(&mut desk, PURCHASES);
    let zoom = |desk: &mut Desk<'_>| desk.cx.update(|cx| view.read(cx).zoom());
    let first = zoom(&mut desk);
    desk.click("zoom-in");
    assert!(zoom(&mut desk) > first);
    desk.click("zoom-out");
    desk.click("zoom-out");
    assert!(zoom(&mut desk) < first);
    desk.click("zoom-fit");
    assert!((zoom(&mut desk) - first).abs() < 0.001);
}

#[gpui_kit::test]
fn the_arrow_keys_go_to_connected_nodes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, _, view) = show(&mut desk, PURCHASES);
    let start = position(&mut desk, &view, 0);
    desk.act(|window, cx| {
        window.pointer_down(start, MouseButton::Left, cx);
        window.pointer_up(start, MouseButton::Left, cx);
    });
    let mut visited = Vec::new();
    for key in ["right", "left", "down", "up", "right", "down", "left"] {
        desk.press(key);
        visited.push(selection(&mut desk, &view));
    }
    assert!(visited.iter().any(|node| *node != Some(Selection::Node(0))));
    assert!(
        visited
            .iter()
            .all(|part| matches!(part, Some(Selection::Node(_))))
    );
}

#[gpui_kit::test]
fn a_node_shows_its_relationships(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, console, view) = show(
        &mut desk,
        "MATCH (c:Customer {name: \"Mina Sato\"}) RETURN c",
    );
    assert_eq!(count(&mut desk, &view), (1, 0));
    desk.act(|_, cx| {
        view.update(cx, |view, cx| view.select(Some(Selection::Node(0)), cx));
    });
    server.fail_next(Request::Run, Error::Closed);
    desk.click("expand");
    let outcome = |desk: &mut Desk<'_>| {
        let text = desk.cx.update(|cx| view.read(cx).outcome().cloned());
        text.unwrap().to_string()
    };
    assert_eq!(outcome(&mut desk), Error::Closed.to_string());

    let before = position(&mut desk, &view, 0);
    desk.click("expand");
    let (nodes, links) = count(&mut desk, &view);
    assert!(nodes > 1 && links > 0);
    assert!(outcome(&mut desk).starts_with("Added "));
    // The known node stays at its position.
    assert_eq!(position(&mut desk, &view, 0), before);
    desk.click("expand");
    assert_eq!(count(&mut desk, &view), (nodes, links));
    let tab = console.clone();
    desk.act(|window, cx| {
        tab.update(cx, |tab, cx| tab.show_view(View::Elements, window, cx));
    });
    assert_eq!(desk.console_table_rows(&console).len(), nodes + links);
}

#[gpui_kit::test]
fn an_expansion_stops(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (_, _, view) = show(
        &mut desk,
        "MATCH (c:Customer {name: \"Mina Sato\"}) RETURN c",
    );
    desk.act(|_, cx| {
        view.update(cx, |view, cx| view.select(Some(Selection::Node(0)), cx));
    });
    desk.begin(|window, cx| window.click("expand", cx));
    desk.begin(|window, cx| window.click("stop-expand", cx));
    desk.finish();
    assert_eq!(count(&mut desk, &view), (1, 0));
}

#[gpui_kit::test]
fn a_table_without_nodes_has_no_picture(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    let console = desk.open_console(
        RECOMMENDATIONS,
        "MATCH (c:Customer) RETURN c.name, c.city LIMIT 5",
    );
    desk.press("cmd-enter");
    assert_eq!(desk.console_results(&console), [(View::Table, 5)]);
    assert!(desk.cx.update(|cx| console.read(cx).graph().is_none()));
}

#[gpui_kit::test]
fn another_node_does_not_show_the_last_expansion(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let (server, _, view) = show(&mut desk, PURCHASES);
    let select = |desk: &mut Desk<'_>, node: usize| {
        desk.begin(|_, cx| {
            view.update(cx, |view, cx| view.select(Some(Selection::Node(node)), cx));
        });
    };
    let outcome = |desk: &mut Desk<'_>| desk.cx.update(|cx| view.read(cx).outcome().cloned());
    select(&mut desk, 0);
    server.fail_next(Request::Run, Error::Closed);
    desk.click("expand");
    assert!(outcome(&mut desk).is_some());
    select(&mut desk, 1);
    assert_eq!(outcome(&mut desk), None);

    // The answer arrives after the user selected another node.
    select(&mut desk, 0);
    desk.begin(|window, cx| window.click("expand", cx));
    select(&mut desk, 1);
    desk.finish();
    assert_eq!(outcome(&mut desk), None);
}
