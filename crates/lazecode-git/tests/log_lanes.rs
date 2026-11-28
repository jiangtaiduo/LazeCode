use lazecode_git::log::{assign_lanes_seeded, lanes_after};
use lazecode_git::model::{CommitInfo, GraphEdge, RefKind, RefLabel};

fn commit(id: &str, parents: &[&str]) -> CommitInfo {
    CommitInfo {
        id: id.to_string(),
        short: id.chars().take(8).collect(),
        message: id.to_string(),
        body: String::new(),
        author: "T".into(),
        email: "t@e".into(),
        time: 0,
        parents: parents.iter().map(|p| p.to_string()).collect(),
        in_head: None,
        refs: vec![RefLabel {
            label: id.to_string(),
            kind: RefKind::LocalBranch,
        }],
        lane: 0,
        lane_count: 1,
        edges: Vec::<GraphEdge>::new(),
    }
}

#[test]
fn lanes_prefix_stable_pagination() {
    // main: a -> e ; branch b merges back with c -> d (two tips)
    let rows = vec![
        commit("a", &["e", "d"]),
        commit("d", &["e"]),
        commit("c", &["d"]),
        commit("b", &["c"]),
        commit("e", &[]),
    ];

    // Full list assignment.
    let mut full = rows.clone();
    assign_lanes_seeded(&mut full, &[]);
    let expected_lanes: Vec<usize> = full.iter().map(|c| c.lane).collect();

    // First page: commit a only. Second page continues from the seed.
    let mut page1 = vec![commit("a", &["e", "d"])];
    assign_lanes_seeded(&mut page1, &[]);
    assert_eq!(page1[0].lane, full[0].lane, "first row lane identical");

    let seed = lanes_after(&page1);
    let mut page2 = vec![commit("d", &["e"]), commit("c", &["d"])];
    assign_lanes_seeded(&mut page2, &seed);
    assert_eq!(
        page2[0].lane, full[1].lane,
        "page 2 first row must reuse the seeded lane"
    );
    let _ = expected_lanes;
}

#[test]
fn lanes_merge_and_fork_shape() {
    let mut rows = vec![
        commit("m", &["e", "c"]), // merge commit
        commit("e", &[]),
        commit("c", &["b"]),
        commit("b", &[]),
    ];
    assign_lanes_seeded(&mut rows, &[]);
    let merge = &rows[0];
    assert_eq!(merge.edges.len(), 2, "two parents, two edges");
    assert!(
        merge.edges.iter().all(|edge| edge.from_lane == merge.lane),
        "both edges leave from the merge node's lane"
    );
    // The first parent keeps the node lane; the second gets another lane.
    assert_ne!(merge.edges[0].to_lane, merge.edges[1].to_lane);
}

#[test]
fn empty_parents_release_lane() {
    let mut rows = vec![commit("root", &[])];
    assign_lanes_seeded(&mut rows, &[]);
    assert_eq!(rows[0].lane_count, 1);
    assert!(lanes_after(&rows).into_iter().all(|lane| lane.is_none()));
}

#[test]
fn dag_layout_and_tree_builders_keep_shape_on_large_inputs() {
    use lazecode_git::model::{BranchInfo, ChangeKind, FileStat};
    use lazecode_git::{
        all_commit_file_dir_paths, build_branch_tree, build_commit_file_tree, compute_dag,
        flatten_branch_tree, flatten_commit_file_tree,
    };
    use std::collections::HashSet;

    let rows = vec![
        commit("m", &["a", "b"]),
        commit("b", &["root"]),
        commit("a", &["root"]),
        commit("root", &[]),
    ];
    let dag = compute_dag(&rows);
    assert_eq!(dag.max_lane, 1);
    assert_eq!(dag.rows["m"].outs, vec![(0, 0), (0, 1)]);
    assert_eq!(dag.rows["b"].node, 1);
    assert_eq!(dag.rows["root"].ins, vec![1]);

    let mut chain = Vec::new();
    for i in (0..150).rev() {
        if i == 0 {
            chain.push(commit("c0", &[]));
        } else {
            let parent = format!("c{}", i - 1);
            chain.push(commit(&format!("c{i}"), &[&parent]));
        }
    }
    let layout = compute_dag(&chain);
    assert_eq!(layout.rows.len(), chain.len());
    assert_eq!(layout.max_lane, 0);
    assert!(chain.iter().all(|c| layout.rows[&c.id].outs.len() <= 1));

    let branches: Vec<BranchInfo> = (0..200)
        .map(|i| BranchInfo {
            name: format!("team/{}/feature/{i}", i % 10),
            full_name: format!("refs/heads/team/{}/feature/{i}", i % 10),
            remote: false,
            current: false,
            target: "abc".into(),
            tracking: None,
            ahead: 0,
            behind: 0,
        })
        .collect();
    let tree = build_branch_tree(&branches);
    let flat = flatten_branch_tree(&tree, &HashSet::new(), 0);
    assert_eq!(flat.iter().filter(|row| !row.is_dir).count(), 200);
    let collapsed: HashSet<String> = flat
        .iter()
        .filter(|row| row.is_dir)
        .map(|row| row.path.clone())
        .collect();
    let folded = flatten_branch_tree(&tree, &collapsed, 0);
    assert!(folded.iter().all(|row| row.is_dir));

    let files: Vec<FileStat> = (0..200)
        .map(|i| FileStat {
            path: format!("src/{}/mod/{i}.rs", i % 10),
            kind: ChangeKind::Modified,
            additions: 1,
            deletions: 0,
            binary: false,
        })
        .collect();
    let file_tree = build_commit_file_tree(&files);
    assert_eq!(file_tree.total_files, 200);
    assert!(all_commit_file_dir_paths(&file_tree).contains(&"src".to_string()));
    let rows = flatten_commit_file_tree(&file_tree, &HashSet::new(), 0);
    assert_eq!(rows.iter().filter(|row| !row.is_dir).count(), 200);
}
