//! Decides what to do from a snapshot of the sway tree. No IPC happens here.

use std::borrow::Cow;
use swayipc::Node;

/// The scratch we want to show or hide.
#[derive(Clone, Copy, Debug, Hash)]
pub enum Target<'a> {
    AppId(&'a str),
    Class(&'a str),
}

impl Target<'_> {
    fn matches(&self, node: &Node) -> bool {
        match self {
            Target::AppId(app_id) => node.app_id.as_deref() == Some(app_id),
            Target::Class(class) => node
                .window_properties
                .as_ref()
                .is_some_and(|properties| properties.class.as_deref() == Some(class)),
        }
    }

    /// Whether the node or any of its descendants is a window of the target.
    pub fn is_in(&self, node: &Node) -> bool {
        self.matches(node) || children(node).any(|child| self.is_in(child))
    }

    fn collect_windows(&self, node: &Node, ids: &mut Vec<i64>) {
        if self.matches(node) {
            ids.push(node.id);
        }
        for child in children(node) {
            self.collect_windows(child, ids);
        }
    }
}

/// What to do with the target. Ids are container ids.
#[derive(Debug, PartialEq)]
pub enum Action {
    Hide(Vec<i64>),
    Show(Vec<i64>),
    /// The windows exist but aren't scratches (anymore), so make them scratches.
    MoveToScratchpad(Vec<i64>),
    Launch,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// Other scratches showing on the focused workspace, to be hidden first.
    pub hide_others: Vec<i64>,
    pub action: Action,
}

fn children(node: &Node) -> impl Iterator<Item = &Node> {
    node.nodes.iter().chain(&node.floating_nodes)
}

fn find(node: &Node, id: i64) -> Option<&Node> {
    if node.id == id {
        return Some(node);
    }
    children(node).find_map(|child| find(child, id))
}

pub fn plan(tree: &Node, focused_workspace: i64, target: Target) -> Result<Plan, &'static str> {
    // scratches have their own special workspace on their own special output
    let scratch_workspace = tree
        .nodes
        .iter()
        .find(|output| output.name.as_deref() == Some("__i3"))
        .and_then(|output| {
            output
                .nodes
                .iter()
                .find(|workspace| workspace.name.as_deref() == Some("__i3_scratch"))
        })
        .ok_or("scratch workspace not found")?;
    let focused_workspace = find(tree, focused_workspace).ok_or("focused workspace not found")?;

    let is_on_focused = |id: i64| {
        focused_workspace
            .floating_nodes
            .iter()
            .any(|node| node.id == id)
    };

    // focus contains the ids of all scratches, both showing and hidden, most recent first
    let (targets, others): (Vec<i64>, Vec<i64>) = scratch_workspace
        .focus
        .iter()
        .partition(|id| find(tree, **id).is_some_and(|node| target.is_in(node)));

    // scratches showing on other outputs can stay there
    let hide_others = others.into_iter().filter(|id| is_on_focused(*id)).collect();

    let (on_focused, mut elsewhere): (Vec<i64>, Vec<i64>) =
        targets.into_iter().partition(|id| is_on_focused(*id));

    let action = if !on_focused.is_empty() {
        Action::Hide(on_focused)
    } else if !elsewhere.is_empty() {
        // the last one shown gets focus, which should be the most recent one
        elsewhere.reverse();
        Action::Show(elsewhere)
    } else {
        let mut windows = Vec::new();
        target.collect_windows(tree, &mut windows);
        if windows.is_empty() {
            Action::Launch
        } else {
            Action::MoveToScratchpad(windows)
        }
    };

    Ok(Plan {
        hide_others,
        action,
    })
}

impl Plan {
    /// Commands are separated by semicolons, and actions sharing one criteria by commas.
    pub fn to_command(&self, exec: &str, resize: Option<&str>) -> String {
        let toggle = |id: &i64| format!("[con_id={id}] scratchpad show");
        let mut commands: Vec<String> = self.hide_others.iter().map(toggle).collect();

        match &self.action {
            Action::Hide(ids) => commands.extend(ids.iter().map(toggle)),
            Action::Show(ids) => commands.extend(ids.iter().map(|id| match resize {
                Some(resize) => format!("{}, resize {resize}, move position center", toggle(id)),
                None => toggle(id),
            })),
            Action::MoveToScratchpad(ids) => commands.extend(
                ids.iter()
                    .map(|id| format!("[con_id={id}] move scratchpad")),
            ),
            Action::Launch => commands.push(format!("exec {}", escape_exec(exec))),
        }

        commands.join("; ")
    }
}

/// Sway would cut the command off at a comma or semicolon, unless it is quoted.
///
/// Sway's parser gets out of sync on the usual `'\''`, so single quotes are put in double quotes.
/// It also treats backslashes inside single quotes as escapes, so those are kept outside.
fn escape_exec(exec: &str) -> Cow<'_, str> {
    if !exec.contains([',', ';']) {
        return exec.into();
    }
    let mut escaped = String::from("eval '");
    for c in exec.chars() {
        match c {
            '\'' => escaped.push_str(r#"'"'"'"#),
            '\\' => escaped.push_str(r"'\\'"),
            _ => escaped.push(c),
        }
    }
    escaped.push('\'');
    escaped.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const WORKSPACE: i64 = 10;
    const OTHER_WORKSPACE: i64 = 20;

    fn node(id: i64, extra: Value) -> Value {
        let rect = json!({"x": 0, "y": 0, "width": 0, "height": 0});
        let mut node = json!({
            "id": id, "name": null, "type": "con", "border": "none", "current_border_width": 0,
            "layout": "none", "orientation": "none", "percent": null, "rect": rect,
            "window_rect": rect, "deco_rect": rect, "geometry": rect, "urgent": false,
            "focused": false, "focus": [], "nodes": [], "floating_nodes": [], "sticky": false,
        });
        for (key, value) in extra.as_object().unwrap() {
            node[key] = value.clone();
        }
        node
    }

    fn window(id: i64, app_id: &str) -> Value {
        node(id, json!({ "app_id": app_id }))
    }

    /// `scratches` lists the ids of all scratches, `hidden` are the ones that aren't showing.
    fn tree(
        scratches: &[i64],
        hidden: Vec<Value>,
        tiled: Vec<Value>,
        floating: Vec<Value>,
        other_floating: Vec<Value>,
    ) -> Node {
        let scratch = node(
            2,
            json!({"name": "__i3_scratch", "focus": scratches, "floating_nodes": hidden}),
        );
        let workspace = node(
            WORKSPACE,
            json!({"nodes": tiled, "floating_nodes": floating}),
        );
        let other = node(OTHER_WORKSPACE, json!({ "floating_nodes": other_floating }));
        serde_json::from_value(node(
            0,
            json!({"nodes": [
                node(1, json!({"name": "__i3", "nodes": [scratch]})),
                node(3, json!({"name": "eDP-1", "nodes": [workspace]})),
                node(4, json!({"name": "DP-1", "nodes": [other]})),
            ]}),
        ))
        .unwrap()
    }

    fn check(tree: &Node, target: &str, hide_others: &[i64], action: Action) {
        let expected = Plan {
            hide_others: hide_others.to_vec(),
            action,
        };
        assert_eq!(plan(tree, WORKSPACE, Target::AppId(target)), Ok(expected));
    }

    #[test]
    fn launches_missing_target_and_hides_others() {
        let tree = tree(&[100], vec![], vec![], vec![window(100, "a")], vec![]);
        check(&tree, "b", &[100], Action::Launch);
    }

    #[test]
    fn shows_hidden_target() {
        let tree = tree(&[100], vec![window(100, "a")], vec![], vec![], vec![]);
        check(&tree, "a", &[], Action::Show(vec![100]));
    }

    #[test]
    fn hides_target_when_focus_is_in_nested_container() {
        let nested = node(
            50,
            json!({"nodes": [node(51, json!({"nodes": [node(52, json!({"focused": true}))]}))]}),
        );
        let tree = tree(&[100], vec![], vec![nested], vec![window(100, "a")], vec![]);
        check(&tree, "a", &[], Action::Hide(vec![100]));
    }

    #[test]
    fn scratches_on_other_outputs_stay_unless_targeted() {
        let tree = tree(
            &[100, 101],
            vec![window(101, "b")],
            vec![],
            vec![],
            vec![window(100, "a")],
        );
        check(&tree, "b", &[], Action::Show(vec![101]));
        check(&tree, "a", &[], Action::Show(vec![100]));
    }

    #[test]
    fn floating_window_that_is_not_a_scratch_is_left_alone() {
        let tree = tree(
            &[100],
            vec![window(100, "a")],
            vec![],
            vec![window(60, "dialog")],
            vec![],
        );
        check(&tree, "a", &[], Action::Show(vec![100]));
    }

    #[test]
    fn tiled_target_is_moved_back_to_scratchpad() {
        let tree = tree(&[], vec![], vec![window(100, "a")], vec![], vec![]);
        check(&tree, "a", &[], Action::MoveToScratchpad(vec![100]));
    }

    #[test]
    fn names_match_exactly() {
        let tree = tree(&[100], vec![window(100, "term10")], vec![], vec![], vec![]);
        check(&tree, "term1", &[], Action::Launch);
        check(&tree, "term.0", &[], Action::Launch);
    }

    #[test]
    fn target_inside_a_scratch_container_toggles_the_container() {
        let group = node(100, json!({"nodes": [window(101, "a"), window(102, "b")]}));
        let tree = tree(&[100], vec![], vec![], vec![group], vec![]);
        check(&tree, "b", &[], Action::Hide(vec![100]));
    }

    #[test]
    fn target_with_several_windows_toggles_them_together() {
        let windows = || vec![window(100, "a"), window(101, "a")];
        // 101 was used most recently, so it is shown last to end up with focus
        let hidden = tree(&[101, 100], windows(), vec![], vec![], vec![]);
        check(&hidden, "a", &[], Action::Show(vec![100, 101]));
        let showing = tree(&[101, 100], vec![], vec![], windows(), vec![]);
        check(&showing, "a", &[], Action::Hide(vec![101, 100]));
    }

    #[test]
    fn matches_class() {
        let xwayland = node(100, json!({"window_properties": {"class": "My App"}}));
        let tree = tree(&[100], vec![xwayland], vec![], vec![], vec![]);
        assert_eq!(
            plan(&tree, WORKSPACE, Target::Class("My App"))
                .unwrap()
                .action,
            Action::Show(vec![100])
        );
        check(&tree, "My App", &[], Action::Launch);
    }

    #[test]
    fn resize_applies_only_when_showing() {
        let command = |action| {
            Plan {
                hide_others: vec![1],
                action,
            }
            .to_command("foot", Some("set 90 ppt"))
        };
        assert_eq!(
            command(Action::Show(vec![2])),
            "[con_id=1] scratchpad show; [con_id=2] scratchpad show, resize set 90 ppt, move position center"
        );
        assert_eq!(
            command(Action::Hide(vec![2])),
            "[con_id=1] scratchpad show; [con_id=2] scratchpad show"
        );
        assert_eq!(
            command(Action::Launch),
            "[con_id=1] scratchpad show; exec foot"
        );
    }

    #[test]
    fn escaped_exec_means_the_same_to_the_shell() {
        assert_eq!(escape_exec("foot -e 'x y'"), "foot -e 'x y'");
        for command in [
            r"printf '%s|' a,b; printf '%s|' c",
            r#"printf '%s|' "it's, ok" 'say "hi"; bye' "#,
            r"printf '%s|' a\\b, 'c\' \; \'",
        ] {
            let run = |command: &str| {
                let output = std::process::Command::new("sh")
                    .args(["-c", command])
                    .output()
                    .unwrap();
                assert!(output.status.success());
                output.stdout
            };
            assert_ne!(escape_exec(command), command);
            assert_eq!(run(&escape_exec(command)), run(command));
        }
    }
}
