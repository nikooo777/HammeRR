use crate::present::Present;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use editor_core::session::entity_graph::{
    Context, Diagram, Direction, Inspection, Layout, MAX_PAGE, NodePosition, Query, Scope,
    Traversal, View,
};
use map_core::ObjectId;
use slint::ComponentHandle;

use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{Actor, SelectMode, Session};
use crate::{EntityGraphEdge, EntityGraphNode, EntityGraphRow, EntityGraphWindow};

const MAX_CANVAS_NODES: usize = 512;
const MAX_CANVAS_EDGES: usize = 2048;
const LOOP_CLEARANCE: f64 = 56.0;

#[derive(Default)]
struct State {
    query: Option<Query>,
    report: Option<Inspection>,
    diagram: Option<Diagram>,
    diagram_serial: u64,
    definitions_serial: u64,
    retired: bool,
}
pub struct Form {
    pub window: EntityGraphWindow,
    state: Rc<RefCell<State>>,
}

fn clear(window: &EntityGraphWindow, state: &RefCell<State>) {
    let retired = state.borrow().retired;
    *state.borrow_mut() = State {
        retired,
        ..State::default()
    };
    window.set_rows(slint::ModelRc::default());
    unavailable_canvas(
        window,
        "Select entities in the map, then choose Use selected entities.",
    );
    window.set_can_act(false);
    window.set_has_next(false);
    window.set_has_previous(false);
    window.set_summary("".into());
    window.set_page_summary("".into());
}

fn unavailable_canvas(window: &EntityGraphWindow, reason: &str) {
    window.set_canvas_ready(false);
    window.set_graph_nodes(slint::ModelRc::default());
    window.set_graph_edges(slint::ModelRc::default());
    window.set_canvas_message(reason.into());
    window.set_chosen_node("".into());
    window.set_chosen_edge(-1);
    window.set_selection_details("".into());
}

fn traversal(window: &EntityGraphWindow) -> Result<Traversal, String> {
    let roots = window
        .get_roots()
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|value| !value.is_empty())
        .take(editor_core::session::entity_graph::MAX_ROOTS + 1)
        .map(|value| match crate::identity::parse_id(value)? {
            ObjectId::Entity(id) => Ok(id),
            _ => Err("Enter entity IDs, such as entity:12".into()),
        })
        .collect::<Result<Vec<_>, String>>()?;
    if roots.len() > editor_core::session::entity_graph::MAX_ROOTS {
        return Err("The graph can start from at most 64 entities. Select fewer.".into());
    }
    let direction = match window.get_direction() {
        1 => Direction::Incoming,
        2 => Direction::Both,
        _ => Direction::Outgoing,
    };
    Ok(Traversal {
        roots,
        direction,
        depth: window.get_depth().unsigned_abs() as usize,
        scope: if window.get_expand_instances() {
            Scope::Expanded
        } else {
            Scope::Authored
        },
        context: Context {
            activator: (!window.get_activator().trim().is_empty())
                .then(|| window.get_activator().trim().to_string()),
            caller: (!window.get_caller_unbound() && !window.get_caller().trim().is_empty())
                .then(|| window.get_caller().trim().to_string()),
            caller_unbound: window.get_caller_unbound(),
        },
    })
}

fn selection_mode(window: &EntityGraphWindow) -> SelectMode {
    match window.get_mode().as_str() {
        "Add" => SelectMode::Add,
        "Remove" => SelectMode::Remove,
        "Toggle" => SelectMode::Toggle,
        _ => SelectMode::Replace,
    }
}

fn present_diagram(window: &EntityGraphWindow, diagram: &Diagram) -> Result<(), String> {
    if diagram.nodes.len() > MAX_CANVAS_NODES || diagram.edges.len() > MAX_CANVAS_EDGES {
        return Err(format!(
            "{} entities and {} connections are too many to draw. Use List, start from fewer entities, or follow fewer steps.",
            diagram.nodes.len(),
            diagram.edges.len()
        ));
    }
    let positions = diagram
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.position))
        .collect::<BTreeMap<_, _>>();
    let nodes = diagram
        .nodes
        .iter()
        .map(|node| EntityGraphNode {
            id: node.id.clone().into(),
            owner: node.owner.clone().into(),
            title: if node.targetname.is_empty() {
                "Unnamed".into()
            } else {
                node.targetname.clone().into()
            },
            subtitle: node.classname.clone().into(),
            x: node.position[0] as f32,
            y: node.position[1] as f32,
            is_root: node.root,
            virtual_node: node.id != node.owner,
        })
        .collect::<Vec<_>>();
    let mut lane_counts = BTreeMap::<(&str, &str), i32>::new();
    let lanes = diagram
        .edges
        .iter()
        .map(|edge| {
            let count = lane_counts
                .entry((edge.source.as_str(), edge.target.as_str()))
                .or_default();
            *count += 1;
            *count - 1
        })
        .collect::<Vec<_>>();
    let edges = diagram
        .edges
        .iter()
        .zip(lanes)
        .map(|(edge, lane)| {
            let source = positions
                .get(edge.source.as_str())
                .ok_or("Graph relationship has no source node")?;
            let target = positions
                .get(edge.target.as_str())
                .ok_or("Graph relationship has no target node")?;
            Ok(EntityGraphEdge {
                source: edge.source.clone().into(),
                target: edge.target.clone().into(),
                source_x: source[0] as f32,
                source_y: source[1] as f32,
                target_x: target[0] as f32,
                target_y: target[1] as f32,
                label: format!("{} → {}", edge.output, edge.input).into(),
                lane,
                lanes: lane_counts[&(edge.source.as_str(), edge.target.as_str())],
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let [width, height] = diagram.node_size;
    let bounds = diagram.nodes.iter().fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |[left, top, right, bottom], node| {
            [
                left.min(node.position[0]),
                top.min(node.position[1]),
                right.max(node.position[0] + width),
                bottom.max(node.position[1] + height + LOOP_CLEARANCE),
            ]
        },
    );
    if !diagram.nodes.is_empty() {
        let [left, top, right, bottom] = bounds.map(|value| value as f32);
        window.set_graph_left(left);
        window.set_graph_top(top);
        window.set_graph_right(right);
        window.set_graph_bottom(bottom);
    }
    window.set_graph_nodes(slint::ModelRc::new(slint::VecModel::from(nodes)));
    window.set_graph_edges(slint::ModelRc::new(slint::VecModel::from(edges)));
    window.set_layout(
        match diagram.layout {
            Layout::Layered => "Layered",
            Layout::Grid => "Grid",
        }
        .into(),
    );
    window.set_pan_x(diagram.view.pan[0] as f32);
    window.set_pan_y(diagram.view.pan[1] as f32);
    window.set_zoom(diagram.view.zoom as f32);
    window.set_canvas_message("".into());
    window.set_canvas_ready(true);
    Ok(())
}

fn change_diagram(
    window: &EntityGraphWindow,
    session: &mut Session,
    state: &RefCell<State>,
    operation: impl FnOnce(&mut Session, &Traversal, &str) -> Result<Diagram, String>,
) {
    let result = (|| {
        let state = state.borrow();
        let query = state.query.as_ref().ok_or("Inspect the graph first")?;
        let snapshot = &state
            .report
            .as_ref()
            .ok_or("Inspect the graph first")?
            .snapshot;
        operation(session, &query.traversal, snapshot)
    })();
    match result {
        Ok(diagram) => retain_diagram(window, state, diagram),
        Err(error) => {
            clear(window, state);
            window.set_message(error.into());
        }
    }
}

fn retain_diagram(window: &EntityGraphWindow, state: &RefCell<State>, diagram: Diagram) {
    state.borrow_mut().diagram_serial = diagram.presentation_serial;
    match present_diagram(window, &diagram) {
        Ok(()) => state.borrow_mut().diagram = Some(diagram),
        Err(error) => {
            state.borrow_mut().diagram = None;
            unavailable_canvas(window, &error);
        }
    }
}

fn choose_node(window: &EntityGraphWindow, state: &RefCell<State>, id: &str) {
    let state = state.borrow();
    let Some(diagram) = state.diagram.as_ref() else {
        return;
    };
    let Some(node) = diagram.nodes.iter().find(|node| node.id == id) else {
        return;
    };
    window.set_chosen_node(id.into());
    window.set_chosen_edge(-1);
    let mut details = format!(
        "{} · {}\n{} · {}{}",
        if node.targetname.is_empty() {
            "Unnamed"
        } else {
            &node.targetname
        },
        node.classname,
        node.id,
        if node.root {
            "the graph starts here".to_owned()
        } else {
            crate::count::count(node.depth, "step from the start", "steps from the start")
        },
        if node.id == node.owner {
            String::new()
        } else {
            format!(" · placed by {}", node.owner)
        },
    );
    if let Some(provenance) = &node.provenance {
        details.push_str(&format!("\n{}", provenance_text(provenance)));
    }
    window.set_selection_details(details.into());
}

fn provenance_text(provenance: &serde_json::Value) -> String {
    let path = provenance["occurrence"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| {
            format!(
                "entity:{} → {}",
                step["helper"],
                step["file"].as_str().unwrap_or("unknown file")
            )
        })
        .collect::<Vec<_>>();
    if path.is_empty() {
        return provenance.to_string();
    }
    format!(
        "{} · child entity:{}",
        path.join(" → "),
        provenance["entity"]
    )
}

fn choose_edge(window: &EntityGraphWindow, state: &RefCell<State>, index: i32) {
    let state = state.borrow();
    let Some(edge) = state.diagram.as_ref().and_then(|diagram| {
        usize::try_from(index)
            .ok()
            .and_then(|index| diagram.edges.get(index))
    }) else {
        return;
    };
    window.set_chosen_node("".into());
    window.set_chosen_edge(index);
    let name = |id: &str| {
        state
            .diagram
            .iter()
            .flat_map(|diagram| &diagram.nodes)
            .find(|node| node.id == id)
            .map(|node| node.targetname.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(id)
            .to_owned()
    };
    let mut details = format!(
        "{} → {}\n{} → {}\n{}",
        edge.output,
        edge.input,
        name(&edge.source),
        name(&edge.target),
        crate::connection_ui::timing(edge.delay, edge.times),
    );
    if !edge.parameter.is_empty() {
        details.push_str(&format!(" · with {}", edge.parameter));
    }
    if name(&edge.target) != edge.target_reference {
        details.push_str(&format!("\nTarget text: {}", edge.target_reference));
    }
    window.set_selection_details(details.into());
}

fn act_on_node(
    window: &EntityGraphWindow,
    session: &mut Session,
    state: &RefCell<State>,
    frame: bool,
) {
    let result = (|| {
        let state = state.borrow();
        let query = state.query.as_ref().ok_or("Inspect the graph first")?;
        let report = state.report.as_ref().ok_or("Inspect the graph first")?;
        let id = window.get_chosen_node().to_string();
        if id.is_empty() {
            return Err("Choose an entity in the graph first".into());
        }
        if frame {
            session
                .frame_entity_graph_nodes(
                    Actor::User,
                    &query.traversal,
                    &report.snapshot,
                    &[id],
                    window.get_aspect(),
                )
                .map(|result| result.matched)
        } else {
            session
                .select_entity_graph_nodes(
                    Actor::User,
                    &query.traversal,
                    &report.snapshot,
                    &[id],
                    selection_mode(window),
                )
                .map(|result| result.matched)
        }
    })();
    match result {
        Ok(_) => window.set_message("".into()),
        Err(error) => {
            clear(window, state);
            window.set_message(error.into());
        }
    }
}
fn root_summary(window: &EntityGraphWindow, session: &Session, roots: &[u32]) {
    let mut labels = roots
        .iter()
        .take(3)
        .filter_map(|&id| {
            session.document().entity(id).map(|entity| {
                let name = entity
                    .properties
                    .get("targetname")
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Unnamed")
                    .chars()
                    .take(40)
                    .collect::<String>();
                let class = entity
                    .classname()
                    .unwrap_or("Unknown class")
                    .chars()
                    .take(40)
                    .collect::<String>();
                format!("{name} · {class} (entity:{id})")
            })
        })
        .collect::<Vec<_>>();
    if roots.len() > 3 {
        labels.push(format!("and {} more", roots.len() - 3));
    }
    window.set_root_summary(if labels.is_empty() {
        "".into()
    } else {
        labels.join("\n").into()
    });
}
fn set_roots(window: &EntityGraphWindow, session: &Session, roots: &[u32]) {
    window.set_roots(
        roots
            .iter()
            .map(|&id| crate::identity::id_string(ObjectId::Entity(id)))
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
    );
    root_summary(window, session, roots);
}

fn use_selection(window: &EntityGraphWindow, session: &Session) {
    let roots = session
        .selected_ids()
        .into_iter()
        .filter_map(|id| match id {
            ObjectId::Entity(id) => Some(id),
            _ => None,
        })
        .collect::<Vec<_>>();
    set_roots(window, session, &roots);
}

fn use_map(window: &EntityGraphWindow, session: &Session) {
    let roots = session
        .document()
        .vmf()
        .entities
        .iter()
        .filter(|entity| {
            !entity.hidden
                && entity
                    .connections
                    .as_ref()
                    .is_some_and(|connections| !connections.is_empty())
        })
        .map(|entity| entity.id)
        .take(editor_core::session::entity_graph::MAX_ROOTS)
        .collect::<Vec<_>>();
    set_roots(window, session, &roots);
}

fn present(window: &EntityGraphWindow, report: &Inspection) {
    let (offset, total, next, rows) = match window.get_section() {
        1 => (
            report.edges.offset,
            report.edges.total,
            report.edges.next_offset,
            report
                .edges
                .rows
                .iter()
                .map(|row| EntityGraphRow {
                    title: format!(
                        "{} → {} · {} → {}",
                        row.source_label, row.target_label, row.output, row.input
                    )
                    .into(),
                    details: format!(
                        "{} · {} → {}{}",
                        crate::connection_ui::timing(row.delay, row.times),
                        row.source,
                        row.target,
                        if row.parameter.is_empty() {
                            String::new()
                        } else {
                            format!(" · with {}", row.parameter)
                        }
                    )
                    .into(),
                })
                .collect::<Vec<_>>(),
        ),
        2 => (
            report.unresolved.offset,
            report.unresolved.total,
            report.unresolved.next_offset,
            report
                .unresolved
                .rows
                .iter()
                .map(|row| EntityGraphRow {
                    title: format!("{} · {}", row.source_label, row.output).into(),
                    details: format!(
                        "{} · {}\n{}",
                        row.source,
                        row.reason,
                        row.raw.replace('\u{1b}', " | ")
                    )
                    .into(),
                })
                .collect(),
        ),
        _ => (
            report.nodes.offset,
            report.nodes.total,
            report.nodes.next_offset,
            report
                .nodes
                .rows
                .iter()
                .map(|row| EntityGraphRow {
                    title: format!(
                        "{} · {}",
                        if row.targetname.is_empty() {
                            "Unnamed"
                        } else {
                            &row.targetname
                        },
                        row.classname
                    )
                    .into(),
                    details: format!(
                        "{} · {}{}",
                        row.id,
                        if row.root {
                            "the graph starts here".to_owned()
                        } else {
                            crate::count::count(
                                row.depth,
                                "step from the start",
                                "steps from the start",
                            )
                        },
                        row.provenance
                            .as_ref()
                            .map(|value| format!("\n{}", provenance_text(value)))
                            .unwrap_or_default(),
                    )
                    .into(),
                })
                .collect(),
        ),
    };
    let mut summary = format!(
        "{} · {}",
        crate::count::count(report.traversal_nodes, "entity", "entities"),
        crate::count::count(report.traversal_edges, "connection", "connections")
    );
    if report.unresolved_connections > 0 {
        summary.push_str(&format!(
            "\n{} in the map with an unknown target. See List → Unknown targets.",
            crate::count::count(report.unresolved_connections, "connection", "connections")
        ));
    }
    window.set_summary(summary.into());
    window.set_page_summary(if rows.is_empty() {
        "".into()
    } else {
        format!("{}–{} of {total}", offset + 1, offset + rows.len()).into()
    });
    window.set_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
    window.set_has_previous(offset > 0);
    window.set_has_next(next.is_some());
    window.set_can_act(true);
}
fn inspect(
    window: &EntityGraphWindow,
    session: &Session,
    state: &RefCell<State>,
    direction: i32,
) -> Result<(), String> {
    let mut query = if direction == 0 {
        Query {
            snapshot: None,
            traversal: traversal(window)?,
            search: window.get_search().to_string(),
            node_offset: 0,
            edge_offset: 0,
            unresolved_offset: 0,
            limit: MAX_PAGE,
        }
    } else {
        state
            .borrow()
            .query
            .clone()
            .ok_or("Inspect the graph before paging")?
    };
    if direction != 0 {
        let offset = match window.get_section() {
            1 => &mut query.edge_offset,
            2 => &mut query.unresolved_offset,
            _ => &mut query.node_offset,
        };
        *offset = if direction > 0 {
            offset.saturating_add(MAX_PAGE)
        } else {
            offset.saturating_sub(MAX_PAGE)
        };
    }
    let report = session.inspect_entity_graph(&query)?;
    query.snapshot = Some(report.snapshot.clone());
    root_summary(window, session, &query.traversal.roots);
    present(window, &report);
    unavailable_canvas(window, "");
    let diagram = match session.inspect_entity_graph_diagram(&query.traversal, &report.snapshot) {
        Ok(diagram) => match present_diagram(window, &diagram) {
            Ok(()) => Some(diagram),
            Err(error) => {
                unavailable_canvas(window, &error);
                None
            }
        },
        Err(error) => {
            unavailable_canvas(
                window,
                &format!("{error}. Use List, or start from fewer entities."),
            );
            None
        }
    };
    *state.borrow_mut() = State {
        query: Some(query),
        report: Some(report),
        diagram,
        diagram_serial: session.entity_graph_diagram_serial(),
        definitions_serial: session.definitions_serial(),
        retired: false,
    };
    window.set_message("".into());
    let untouched = state
        .borrow()
        .diagram
        .as_ref()
        .is_some_and(|diagram| diagram.view == View::default());
    if untouched {
        window.set_fit_due(true);
    }
    Ok(())
}

fn refresh(window: &EntityGraphWindow, session: &Session, state: &RefCell<State>) {
    if window.get_roots().trim().is_empty() {
        clear(window, state);
        return;
    }
    if let Err(error) = inspect(window, session, state, 0) {
        clear(window, state);
        window.set_message(error.into());
    }
}

fn admitted(
    window: &slint::Weak<EntityGraphWindow>,
    access: &DocumentContinuation,
    state: &RefCell<State>,
    body: impl FnOnce(&EntityGraphWindow, &mut Session),
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    if state.borrow().retired {
        window.set_message("Entity graph window is retired".into());
        window.set_can_act(false);
        return;
    }
    let result = access.upgrade().and_then(|access| {
        access.with_session(|session| {
            body(&window, session);
            Ok(())
        })
    });
    if let Err(error) = result {
        clear(&window, state);
        window.set_message(error.into());
    }
}
impl Form {
    pub fn new(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let window = EntityGraphWindow::new()?;
        let state = Rc::new(RefCell::new(State::default()));
        window.on_choose_node({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move |id| {
                admitted(&window, &access, &state, |window, _| {
                    choose_node(window, &state, &id);
                })
            }
        });
        window.on_choose_edge({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move |index| {
                admitted(&window, &access, &state, |window, _| {
                    choose_edge(window, &state, index);
                })
            }
        });
        window.on_arrange({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    let layout = if window.get_layout() == "Grid" {
                        Layout::Grid
                    } else {
                        Layout::Layered
                    };
                    change_diagram(window, session, &state, |session, traversal, snapshot| {
                        session.layout_entity_graph(traversal, snapshot, layout)
                    });
                })
            }
        });
        window.on_reset_diagram({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    change_diagram(window, session, &state, |session, traversal, snapshot| {
                        session.reset_entity_graph_diagram(traversal, snapshot)
                    });
                })
            }
        });
        window.on_move_node({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move |id, x, y| {
                admitted(&window, &access, &state, |window, session| {
                    change_diagram(window, session, &state, |session, traversal, snapshot| {
                        session.update_entity_graph_diagram(
                            traversal,
                            snapshot,
                            &[NodePosition {
                                id: id.to_string(),
                                position: [f64::from(x), f64::from(y)],
                            }],
                            None,
                        )
                    });
                })
            }
        });
        window.on_change_view({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move |x, y, zoom| {
                admitted(&window, &access, &state, |window, session| {
                    change_diagram(window, session, &state, |session, traversal, snapshot| {
                        session.update_entity_graph_diagram(
                            traversal,
                            snapshot,
                            &[],
                            Some(View {
                                pan: [f64::from(x), f64::from(y)],
                                zoom: f64::from(zoom),
                            }),
                        )
                    });
                })
            }
        });
        window.on_select_node({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    act_on_node(window, session, &state, false);
                })
            }
        });
        window.on_frame_node({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    act_on_node(window, session, &state, true);
                })
            }
        });
        window.on_fields_changed({
            let (window, state) = (window.as_weak(), state.clone());
            move || {
                if let Some(window) = window.upgrade() {
                    clear(&window, &state);
                }
            }
        });
        window.on_change_section({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    let changed = state.borrow().report.as_ref().is_some_and(|report| {
                        report.generation != session.document_generation()
                            || report.revision != session.document().revision()
                    });
                    if changed {
                        refresh(window, session, &state);
                    } else if let Some(report) = state.borrow().report.as_ref() {
                        present(window, report);
                    }
                })
            }
        });
        window.on_roots_from_selection({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    use_selection(window, session);
                    refresh(window, session, &state);
                })
            }
        });
        window.on_roots_from_map({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    use_map(window, session);
                    refresh(window, session, &state);
                })
            }
        });
        window.on_inspect({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    refresh(window, session, &state);
                })
            }
        });
        window.on_page({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move |direction| {
                admitted(&window, &access, &state, |window, session| {
                    if let Err(error) = inspect(window, session, &state, direction) {
                        clear(window, &state);
                        window.set_message(error.into());
                    }
                })
            }
        });
        window.on_select_connected({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    let result = (|| {
                        let state = state.borrow();
                        let report = state
                            .report
                            .as_ref()
                            .ok_or("Inspect the graph before selecting")?;
                        session.select_entity_graph(
                            Actor::User,
                            &traversal(window)?,
                            &report.snapshot,
                            selection_mode(window),
                        )
                    })();
                    match result {
                        Ok(_) => window.set_message("".into()),
                        Err(error) => {
                            clear(window, &state);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_frame_connected({
            let (window, access, state) = (window.as_weak(), access.downgrade(), state.clone());
            move || {
                admitted(&window, &access, &state, |window, session| {
                    let result = (|| {
                        let state = state.borrow();
                        let report = state
                            .report
                            .as_ref()
                            .ok_or("Inspect the graph before framing")?;
                        session.frame_entity_graph(
                            Actor::User,
                            &traversal(window)?,
                            &report.snapshot,
                            window.get_aspect(),
                        )
                    })();
                    match result {
                        Ok(_) => window.set_message("".into()),
                        Err(error) => {
                            clear(window, &state);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_close_dialog({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    let _ = window.hide();
                }
            }
        });
        window.window().on_close_requested({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    let _ = window.hide();
                }
                slint::CloseRequestResponse::HideWindow
            }
        });
        clear(&window, &state);
        Ok(Self { window, state })
    }
    pub fn show(&self, session: &Session, aspect: f32) -> Result<(), slint::PlatformError> {
        use_selection(&self.window, session);
        if self.window.get_roots().is_empty() {
            use_map(&self.window, session);
        }
        self.window.set_aspect(aspect);
        self.window.show_in_front()?;
        if !self.state.borrow().retired {
            refresh(&self.window, session, &self.state);
        }
        Ok(())
    }
    pub(crate) fn hide_windows(&self, errors: &mut Vec<String>) {
        self.state.borrow_mut().retired = true;
        clear(&self.window, &self.state);
        self.window
            .set_message("Entity graph window is retired".into());
        crate::ui::hide_window("Entity graph", self.window.window(), errors);
    }

    pub fn refresh_visible(&self, session: &Session, aspect: f32) {
        if !self.window.window().is_visible() {
            return;
        }
        self.window.set_aspect(aspect);
        let changed = {
            let state = self.state.borrow();
            state.report.as_ref().is_some_and(|report| {
                report.generation != session.document_generation()
                    || report.revision != session.document().revision()
                    || (report.source_scope == Scope::Expanded
                        && state.definitions_serial != session.definitions_serial())
            })
        };
        if changed {
            refresh(&self.window, session, &self.state);
            return;
        }
        let request = {
            let state = self.state.borrow();
            if state.diagram_serial == session.entity_graph_diagram_serial() {
                None
            } else {
                state
                    .query
                    .as_ref()
                    .zip(state.report.as_ref())
                    .map(|(query, report)| (query.traversal.clone(), report.snapshot.clone()))
            }
        };
        if let Some((traversal, snapshot)) = request {
            match session.inspect_entity_graph_diagram(&traversal, &snapshot) {
                Ok(diagram) => retain_diagram(&self.window, &self.state, diagram),
                Err(error) => {
                    clear(&self.window, &self.state);
                    self.window.set_message(error.into());
                }
            }
        }
    }
}
