//! U0 契约层 / 落盘层的**构造校验工具**（不是单元测试，不参与 `cargo test`）。
//!
//! 用法：`cargo run -p panel_agent_group --bin caps_check -- <一个空目录>`
//!
//! 为什么要有它：本仓纪律是「不写、不跑、不改、不适配 `cargo test`」，
//! 但契约与落盘的不变量又不能只靠"看着对"就算过。所以这里把每条死规矩都真跑一遍：
//! 真构造、真落盘、真读回、真造坏档、真被拒。退出码 0 = 全过，非 0 = 有 FAIL，
//! 由调用方 `echo "EXIT=$?"` 直读，**不许接 `| tail`**（曾因管道尾命令误报成功）。
//!
//! 安全：给的目标目录必须不存在或为空，且落点若命中 `.claude` / `.qoder` / `.cwork`
//! 会被 `ArchiveRoot` 直接拒绝——所以它不会碰真实数据目录。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use panel_agent_group::contract::{
    AgentId, Group, GroupId, Membership, NewRole, ROLE_COLORS, Role, RoleColor, RoleId, SeatBoard,
    Task, TaskBoard, TaskId, TaskStatus, color_for_identity, identity_key,
};
use panel_agent_group::error::ContractError;
use panel_agent_group::groups_file::{
    group_filename, load_groups_dir, parse_group_file, render_group_file, slugify as group_slugify,
    write_group_file,
};
use panel_agent_group::persona::{
    ChildLaunchKind, ChildRoleDecision, Persona, PersonaChannel, apply, decide_child_role,
    persona_body, resolve_agent_addresses,
};
use panel_agent_group::roles_file::{
    load_roles_dir, palette_names, parse_role_file, render_role_file, role_filename, slugify,
    write_role_file,
};
use panel_agent_group::storage::{ArchiveRoot, Load, Store};
use panel_agent_group::tasks_file::{
    load_tasks_dir, parse_task_file, render_task_file, task_filename, write_task_file,
};

/// 角色档形状（与将来 app 侧一致：固定档名 + uuid 主键 map）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RolesFile {
    v: u32,
    roles: BTreeMap<RoleId, panel_agent_group::Role>,
}

/// 群档形状。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct GroupsFile {
    v: u32,
    groups: BTreeMap<GroupId, Group>,
}

/// 用来证明「非法 id 会让整档判坏」的最小形状。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct IdProbe {
    ids: Vec<TaskId>,
}

struct Runner {
    pass: usize,
    fail: usize,
}

impl Runner {
    fn check(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        if ok {
            self.pass += 1;
            println!("PASS  {name}");
        } else {
            self.fail += 1;
            println!("FAIL  {name} — {}", detail.into());
        }
    }

    /// 断言"必须被拒且原因可见"，同时把原因本身当作证据打出来。
    fn check_rejected(&mut self, name: &str, result: Result<impl Sized, ContractError>) {
        match result {
            Ok(_) => self.check(name, false, "本该被拒，却成功了"),
            Err(error) => {
                let reason = error.to_string();
                let visible = !reason.is_empty();
                self.check(name, visible, format!("拒绝原因为空：{error}"));
                println!("      拒因：{reason}");
            }
        }
    }
}

fn agent(id: &str) -> AgentId {
    AgentId::build(format!("agent-{id}")).expect("测试用 agent id 合法")
}

fn main() {
    let mut argv = std::env::args().skip(1);
    let Some(target) = argv.next() else {
        eprintln!("用法：caps_check <一个空目录>");
        std::process::exit(2);
    };
    let target = PathBuf::from(target);
    if target.exists()
        && std::fs::read_dir(&target)
            .map(|mut rd| rd.next().is_some())
            .unwrap_or(true)
    {
        eprintln!(
            "拒绝运行：{} 不是空目录（本工具只允许在空目录里造数据）",
            target.display()
        );
        std::process::exit(2);
    }

    let mut r = Runner { pass: 0, fail: 0 };

    // --- 1. 色板与落色：名单+顺序是契约 -------------------------------------
    let palette_ok = ROLE_COLORS
        .iter()
        .map(|c| format!("{c:?}").to_lowercase())
        .eq([
            "red", "orange", "yellow", "green", "blue", "purple", "pink", "cyan",
        ]);
    r.check(
        "色板名单与顺序 = 契约",
        palette_ok,
        "名单顺序变了，同一身份会换脸",
    );
    r.check(
        "越界下标回落不 panic",
        RoleColor::from_index(8) == RoleColor::Red && RoleColor::from_index(9) == RoleColor::Orange,
        "from_index 越界行为不对",
    );
    let stable = color_for_identity("a1", Some("r1")) == color_for_identity("a1", Some("r1"));
    r.check("同一身份稳定落色（非随机）", stable, "两次算出不同色");
    let spread: usize = (0..32)
        .map(|i| color_for_identity(&format!("agent{i}"), Some("role")))
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|w| w[0] != w[1])
        .count();
    r.check(
        "身份键不同确实会落不同色",
        spread >= 8,
        format!("32 个身份里只有 {spread} 处出现色差，落色可能退化成常量"),
    );
    r.check(
        "身份键格式单点",
        identity_key("a", None) == "a::" && identity_key("a", Some("b")) == "a::b",
        "裸座与带角色身份键形状不对",
    );

    // --- 2. 角色边界 --------------------------------------------------------
    let name80 = "名".repeat(80);
    let ok_role = Role::create(NewRole {
        name: name80.clone(),
        description: "看一下 diff，只报真问题".into(),
        persona: "你是代码审查者".into(),
        model: None,
        color: RoleColor::Cyan,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check(
        "角色名 80 字收",
        ok_role.is_ok(),
        format!("{:?}", ok_role.as_ref().err()),
    );

    let too_long = Role::create(NewRole {
        name: "名".repeat(81),
        description: "x".into(),
        persona: "x".into(),
        model: None,
        color: RoleColor::Red,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("角色名 81 字拒", too_long);

    let persona_over = Role::create(NewRole {
        name: "ok".into(),
        description: "x".into(),
        persona: "p".repeat(8_001),
        model: None,
        color: RoleColor::Red,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("人设正文 8001 字拒", persona_over);

    let empty_name = Role::create(NewRole {
        name: "   ".into(),
        description: "x".into(),
        persona: "x".into(),
        model: None,
        color: RoleColor::Red,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("空白角色名拒", empty_name);

    // --- 3. 角色改名不换主键 ------------------------------------------------
    let mut role = ok_role.expect("上面已断言成功");
    let id_before = role.id.clone();
    role.rename("代码审查").expect("改名应成功");
    r.check(
        "改名只动名字，id 永不换",
        role.id == id_before && role.name == "代码审查",
        format!("id {:?} → {:?}", id_before, role.id),
    );

    // --- 3b. 模型名边界（set_model：表单入口与 create 共用同一闸） ----------
    let model_ok = role.set_model(Some("gpt-4o".into()));
    r.check(
        "模型名 set_model 正常值收",
        model_ok.is_ok() && role.model.as_deref() == Some("gpt-4o"),
        format!("{:?}", model_ok.as_ref().err()),
    );
    let model120 = role.set_model(Some("m".repeat(120)));
    r.check(
        "模型名 120 字收",
        model120.is_ok(),
        format!("{:?}", model120.as_ref().err()),
    );
    let model_over = Role::create(NewRole {
        name: "ok".into(),
        description: "x".into(),
        persona: "x".into(),
        model: Some("m".repeat(121)),
        color: RoleColor::Red,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("模型名 121 字拒（create 侧）", model_over);
    let model_touch = role.model.clone();
    let model_over_set = role.set_model(Some("m".repeat(121)));
    r.check_rejected("模型名 121 字拒（set_model 侧）", model_over_set);
    r.check(
        "set_model 越界被拒不换现值",
        role.model == model_touch,
        format!("现值 {:?}", role.model),
    );
    role.set_model(None).expect("清除模型名应成功");
    r.check(
        "set_model(None) 清除生效",
        role.model.is_none(),
        format!("残留 {:?}", role.model),
    );

    // --- 4/5. 群成员与改名 --------------------------------------------------
    let mut group = Group::new("工作群", "/tmp/one").expect("建群应成功");
    let group_id_before = group.id.clone();
    let mut added = 0;
    let mut already = 0;
    for i in 0..10 {
        match group.add_member(agent(&i.to_string())) {
            Ok(Membership::Added) => added += 1,
            Ok(Membership::Already) => already += 1,
            Err(e) => {
                r.check("加满 10 个成员中途就失败", false, e.to_string());
                break;
            }
        }
    }
    r.check(
        "加成员：10 个全收到、无重复",
        added == 10 && already == 0 && group.members.len() == 10,
        format!(
            "added={added} already={already} len={}",
            group.members.len()
        ),
    );
    let over = group.add_member(agent("11"));
    match over {
        Err(error) => {
            let reason = error.to_string();
            r.check(
                "第 11 个成员拒且给出可见原因",
                reason.contains("上限"),
                format!("原因不可读：{reason}"),
            );
        }
        Ok(_) => r.check("第 11 个成员拒且给出可见原因", false, "竟然加上了"),
    }
    let dup = group.add_member(agent("1")).expect("重复加不该报错");
    r.check(
        "重复加同 agent 返回 Already 且不新增",
        dup == Membership::Already && group.members.len() == 10,
        format!("dup={dup:?} len={}", group.members.len()),
    );
    let absent = group.remove_member(&agent("99"));
    r.check_rejected("移除不在群里的 agent 明确报错", absent.map(|_| ()));
    group.rename("工作群二").expect("群改名应成功");
    r.check(
        "群改名只动展示名，主键不变",
        group.id == group_id_before && group.display_name == "工作群二",
        "主键跟着名字变了",
    );

    // --- 6. sanitize 碰撞整类：档名与名字无关 -------------------------------
    let root = ArchiveRoot::new(&target).expect("合法落点应可建");
    let (mut stores_groups, load) =
        Store::<GroupsFile>::open(root.clone(), "groups.json").expect("开群档应成功");
    r.check(
        "空目录首次开档 = NotFound",
        matches!(load, Load::NotFound),
        "首开不是 NotFound",
    );
    let mut g1 = Group::new("a b", "/tmp/one").expect("建群应成功");
    let mut g2 = Group::new("a_b", "/tmp/one").expect("建群应成功");
    g1.add_member(agent("x")).expect("加成员应成功");
    g2.add_member(agent("y")).expect("加成员应成功");
    let mut file = GroupsFile {
        v: 1,
        ..Default::default()
    };
    file.groups.insert(g1.id.clone(), g1.clone());
    file.groups.insert(g2.id.clone(), g2.clone());
    stores_groups.save(&file).expect("写群档应成功");
    let reloaded = stores_groups.reload().expect("重读应成功");
    let names = reloaded_to_names(&reloaded).unwrap_or_default();
    r.check(
        "「a b」与「a_b」是两个独立档条目，不共用文件",
        names.len() == 2
            && names.iter().any(|n| n == "a b")
            && names.iter().any(|n| n == "a_b")
            && g1.id != g2.id,
        format!("读到 {} 条：{names:?}", names.len()),
    );

    // --- 7. 座位 ------------------------------------------------------------
    let mut seats = SeatBoard::default();
    let mut seat_err = None;
    for i in 0..12 {
        if let Err(e) = seats.add(agent(&i.to_string()), Some(RoleId::generate())) {
            seat_err = Some(e);
        }
    }
    r.check(
        "前 12 把座位都收到",
        seat_err.is_none() && seats.seats.len() == 12,
        format!("{:?}", seat_err.map(|e| e.to_string())),
    );
    match seats.add(agent("13"), Some(RoleId::generate())) {
        Ok(_) => r.check("第 13 把座位拒", false, "竟然加上了"),
        Err(e) => {
            r.check(
                "第 13 把座位拒且给出可见原因",
                e.to_string().contains("上限"),
                e.to_string(),
            );
        }
    }
    let first_key = seats.seats[0].key();
    let same_again = seats.add(
        seats.seats[0].agent_id.clone(),
        seats.seats[0].role_id.clone(),
    );
    r.check(
        "同 (agent, role) 不重复占位",
        same_again == Ok(Membership::Already) && seats.seats[0].key() == first_key,
        format!("{same_again:?}"),
    );
    let seat_id_before = seats.seats[0].id.clone();
    seats.seats[0].set_role(None);
    r.check(
        "座位换角色后 id 不变（钉位顺序不乱）",
        seats.seats[0].id == seat_id_before && seats.seats[0].role_id.is_none(),
        "座位 id 跟着角色变了",
    );
    let tail_id = seats.seats[11].id.clone();
    let removed = seats.remove(&tail_id);
    r.check(
        "收起一把座位后名单减一",
        removed && seats.seats.len() == 11,
        format!("removed={removed} len={}", seats.seats.len()),
    );
    let orphan = RoleId::generate();
    seats
        .add(agent("z"), Some(orphan.clone()))
        .expect("加一把带角色的座位");
    let before = seats.seats.len();
    let touched = seats.demote_seats_of_role(&orphan);
    r.check(
        "删角色只把座位降级为裸座，不丢椅子",
        touched == 1 && seats.seats.len() == before,
        format!("touched={touched} len {} → {before}", seats.seats.len()),
    );

    // --- 8/9. 任务双向边与未完成挡路者 --------------------------------------
    let mut board = TaskBoard::default();
    let a = Task::new("写契约", "", None).expect("建任务应成功");
    let b = Task::new("写落盘", "", None).expect("建任务应成功");
    let (a_id, b_id) = (a.id.clone(), b.id.clone());
    board.insert(a);
    board.insert(b);
    board.add_dependency(&a_id, &b_id).expect("加依赖应成功");
    r.check(
        "一条依赖同时写两面",
        board
            .get(&a_id)
            .is_some_and(|t| t.blocked_by.contains(&b_id))
            && board.get(&b_id).is_some_and(|t| t.blocks.contains(&a_id)),
        "只写了一面——增量替换就是这毛病",
    );
    r.check_rejected("自环依赖拒", board.add_dependency(&a_id, &a_id));
    r.check_rejected(
        "依赖不存在的任务拒",
        board.add_dependency(&a_id, &TaskId::generate()),
    );
    board.remove(&b_id);
    r.check(
        "删任务后别人身上的悬空边一起清掉",
        board.get(&a_id).is_some_and(|t| t.blocked_by.is_empty()),
        "留下了指向已删任务的依赖",
    );
    let c = Task::new("收尾", "", None).expect("建任务应成功");
    let d = Task::new("前置", "", None).expect("建任务应成功");
    let (c_id, d_id) = (c.id.clone(), d.id.clone());
    board.insert(c);
    board.insert(d);
    board.add_dependency(&c_id, &d_id).expect("加依赖应成功");
    let open_before = board.open_blockers(&c_id).len();
    if let Some(task) = board.tasks.get_mut(&d_id) {
        task.set_status(TaskStatus::Completed);
    }
    r.check(
        "open_blockers 只数没做完的（且有真生产者）",
        open_before == 1 && board.open_blockers(&c_id).is_empty(),
        format!(
            "before={open_before} after={}",
            board.open_blockers(&c_id).len()
        ),
    );
    r.check(
        "status 不从依赖边反推（派生字段零生产者的教训）",
        board
            .get(&c_id)
            .is_some_and(|t| t.status == TaskStatus::Pending),
        "blocked_by 非空就把状态改了，正是当年恒显 Paused 那个 bug 的形状",
    );

    // --- 9b. 任务文件式载体（派工真数据 / 双向边整表补齐 / 坏档可见） ----------
    let tasks_dir = target.join("tasks_md");
    let mut t_plan = Task::new("[规划] 任务板", "第一段\n第二段", None).expect("建任务应成功");
    let mut t_impl = Task::new("[实现] 任务板", "", None).expect("建任务应成功");
    let (tp_id, ti_id) = (t_plan.id.clone(), t_impl.id.clone());
    t_plan.blocks = vec![ti_id.clone()];
    t_impl.blocked_by = vec![tp_id.clone()];
    t_impl.status = TaskStatus::Blocked;
    let tp_assignee = AgentId::from_raw("claude");
    t_impl.assignee = Some(tp_assignee.clone());
    t_impl.group_id = Some(GroupId::build("g-u6probe").expect("群 id 合法"));
    let p1 = write_task_file(&tasks_dir, &t_plan).expect("写规划档应成功");
    let p2 = write_task_file(&tasks_dir, &t_impl).expect("写实现档应成功");
    r.check(
        "任务文件名是 <slug>--<id8>.md",
        p1.file_name().is_some_and(|n| {
            n == task_filename(&t_plan.title, t_plan.id.as_str()).as_str()
                && n.to_string_lossy().contains("任务板")
                && n.to_string_lossy().ends_with(".md")
        }),
        format!("{p1:?}"),
    );
    let loaded = load_tasks_dir(&tasks_dir);
    r.check(
        "整表重读无损（标题/多行详情/派工/状态/归属）",
        loaded.errors.is_empty()
            && loaded.board.tasks.len() == 2
            && loaded
                .board
                .get(&tp_id)
                .is_some_and(|t| t.title == "[规划] 任务板" && t.detail == "第一段\n第二段")
            && loaded.board.get(&ti_id).is_some_and(|t| {
                t.assignee.as_ref().map(|a| a.as_str()) == Some("claude")
                    && t.status == TaskStatus::Blocked
                    && t.group_id.as_ref().map(|g| g.as_str()) == Some("g-u6probe")
            }),
        format!("{} {:?}", loaded.summary(), loaded.errors),
    );
    // 单面漏写：只留下游档（上游档删掉），blocked_by 仍在；再验双向补齐要两面都补。
    std::fs::remove_file(&p1).expect("删规划档应成功");
    let one_side = load_tasks_dir(&tasks_dir);
    r.check(
        "悬空依赖不拒加载、open_blockers 兜底（R-3 可见而非扩大拒绝面）",
        one_side.errors.is_empty()
            && one_side
                .board
                .get(&ti_id)
                .is_some_and(|t| !t.blocked_by.is_empty())
            && one_side.board.open_blockers(&ti_id).is_empty(),
        format!("{:?}", one_side.errors),
    );
    write_task_file(&tasks_dir, &t_plan).expect("重写规划档应成功");
    let both = load_tasks_dir(&tasks_dir);
    r.check(
        "双向边整表补齐（只写 blocks 一面，另一面自动出现）",
        both.board
            .get(&ti_id)
            .is_some_and(|t| t.blocked_by.len() == 1)
            && both.board.get(&tp_id).is_some_and(|t| t.blocks.len() == 1),
        format!("{:?}", both.board.get(&ti_id).map(|t| &t.blocked_by)),
    );
    // 环：a blocked_by b 且 b blocked_by a（两档各自合法，只有整表能判）。
    let loop_dir = target.join("tasks_loop");
    let mut la = Task::new("环A", "", None).expect("建任务应成功");
    let mut lb = Task::new("环B", "", None).expect("建任务应成功");
    let (la_id, lb_id) = (la.id.clone(), lb.id.clone());
    la.blocked_by = vec![lb_id.clone()];
    lb.blocked_by = vec![la_id.clone()];
    write_task_file(&loop_dir, &la).expect("写环A应成功");
    write_task_file(&loop_dir, &lb).expect("写环B应成功");
    let looped = load_tasks_dir(&loop_dir);
    r.check(
        "手填依赖成环 → 整表重读报可见原因",
        looped.errors.iter().any(|e| e.reason.contains("依赖成环")),
        format!("{:?}", looped.errors),
    );
    // 坏档逐条可见 + 未知键拒绝 + 非法 status 拒绝。
    let bad_dir = target.join("tasks_bad");
    std::fs::create_dir_all(&bad_dir).expect("建坏档目录应成功");
    std::fs::write(bad_dir.join("坏档.md"), "---\nid: t-bad\n---\n").expect("写缺标题档应成功");
    std::fs::write(
        bad_dir.join("未知键.md"),
        "---\nid: t-x\ntitle: x\nowner: me\n---\n",
    )
    .expect("写未知键档应成功");
    std::fs::write(
        bad_dir.join("坏状态.md"),
        "---\nid: t-s\ntitle: s\nstatus: doing\n---\n",
    )
    .expect("写坏状态档应成功");
    let bad = load_tasks_dir(&bad_dir);
    r.check(
        "坏档逐条带原因、计数可见（R-3）",
        bad.board.tasks.is_empty()
            && bad.errors.len() == 3
            && bad.errors.iter().all(|e| !e.path.as_os_str().is_empty())
            && bad
                .errors
                .iter()
                .any(|e| e.reason.contains("未知 frontmatter 键 `owner`"))
            && bad.errors.iter().any(|e| e.reason.contains("非法 status")),
        format!("{} {:?}", bad.summary(), bad.errors),
    );
    // 写侧拒绝：单值约定 + 控制字符。
    let mut multi = Task::new("多前置", "", None).expect("建任务应成功");
    multi.blocked_by = vec![TaskId::generate(), TaskId::generate()];
    r.check(
        "渲染拒绝多值依赖边（载体单值约定）",
        render_task_file(&multi).is_err(),
        "多 blocked_by 竟然渲染成功".to_owned(),
    );
    let mut ctrl = Task::new("控制符", "坏\t制表符", None).expect("建任务应成功");
    ctrl.detail = "x\u{7}y".to_owned();
    r.check(
        "渲染拒绝换行以外的控制字符",
        render_task_file(&ctrl).is_err(),
        "控制字符竟然渲染成功".to_owned(),
    );
    // 往返：render → parse 全字段无损。
    let round =
        parse_task_file(&p2, &render_task_file(&t_impl).expect("渲染应成功")).expect("回读应成功");
    r.check(
        "render→parse 往返无损（含中文标题/块标量详情/assignee/status）",
        round.id == t_impl.id
            && round.title == t_impl.title
            && round.detail == t_impl.detail
            && round.status == t_impl.status
            && round.assignee.as_ref().map(|a| a.as_str()) == Some("claude")
            && round.blocked_by == t_impl.blocked_by
            && round.group_id.as_ref().map(|g| g.as_str()) == Some("g-u6probe"),
        format!("{round:?}"),
    );
    let _ = std::fs::remove_dir_all(&tasks_dir);
    let _ = std::fs::remove_dir_all(&loop_dir);
    let _ = std::fs::remove_dir_all(&bad_dir);

    // --- 10/11. 落盘三态：NotFound / Loaded / Corrupt -----------------------
    let (mut roles_store, first) =
        Store::<RolesFile>::open(root.clone(), "roles.json").expect("开角色档应成功");
    r.check(
        "新建角色档 = NotFound",
        matches!(first, Load::NotFound),
        "首开不是 NotFound",
    );
    let mut roles = RolesFile {
        v: 1,
        ..Default::default()
    };
    roles.roles.insert(role.id.clone(), role.clone());
    roles_store.save(&roles).expect("写角色档应成功");
    let (state, _) = read_dir_absent_tmp(&target);
    r.check("写完后没有残留临时档", state, "目录里还有 .tmp-* 未清");
    r.check(
        "文件权限 0600（unix）",
        unix_mode_is(&target.join("roles.json"), 0o600),
        "权限位不对",
    );
    let loaded = roles_store.reload().expect("重读不该失败");
    let detail = match &loaded {
        Load::Loaded(file) => match file.roles.get(&role.id) {
            Some(stored) if stored.name == "代码审查" => String::new(),
            Some(other) => format!("读回的名字是「{}」", other.name),
            None => "读回的档里没有这个角色".to_owned(),
        },
        Load::NotFound => "档凭空消失".to_owned(),
        Load::Corrupt { reason, .. } => format!("档被判坏：{reason}"),
    };
    r.check(
        "save 后 reload = Loaded 且内容回来",
        detail.is_empty(),
        detail,
    );

    std::fs::write(target.join("roles.json"), "{ 这不是合法 JSON").expect("造坏档应成功");
    let bad = roles_store.reload().expect("坏档读取本身不该失败");
    let backup = bad.backup().map(PathBuf::from);
    r.check(
        "坏档判 Corrupt 而不是当不存在",
        matches!(bad, Load::Corrupt { .. }) && roles_store.is_quarantined(),
        "坏档被静默当成空档了——这就是不可逆毁档的入口",
    );
    r.check(
        "坏档已备份成 .corrupt-<ts>（R-4）",
        backup.as_deref().is_some_and(|p| p.exists()),
        format!("备份不存在：{:?}", backup),
    );
    match roles_store.save(&roles) {
        Err(e) => r.check(
            "隔离态拒绝覆盖写（禁未经确认的不可逆操作）",
            e.to_string().contains("隔离"),
            e.to_string(),
        ),
        Ok(_) => r.check(
            "隔离态拒绝覆盖写（禁未经确认的不可逆操作）",
            false,
            "坏档被直接顶替",
        ),
    }
    let dropped = roles_store.resolve_quarantine();
    r.check(
        "显式确认后才恢复写权限",
        dropped.is_some() && !roles_store.is_quarantined() && roles_store.save(&roles).is_ok(),
        "解除隔离或重新写入没生效",
    );

    std::fs::write(target.join("tasks_probe.json"), "   ").expect("写空档应成功");
    let empty =
        Store::<IdProbe>::open(root.clone(), "tasks_probe.json").expect("开空档不该 IO 失败");
    r.check(
        "空档也判 Corrupt（原子写不可能产出空档）",
        empty.1.is_corrupt() && empty.0.is_quarantined(),
        "空档被当 NotFound，等于静默起新档",
    );

    std::fs::write(target.join("ids_probe.json"), "{\"ids\":[\"\"]}").expect("写非法 id 应成功");
    let bad_id = Store::<IdProbe>::open(root.clone(), "ids_probe.json").expect("开档不该 IO 失败");
    r.check(
        "非法空 id 让整档判坏，不静默变成空身份",
        bad_id.1.is_corrupt(),
        "TryFrom 校验没生效，坏数据会被读成一个没名字的东西",
    );

    // --- 12/13/14. 越界落点与写所有权 ---------------------------------------
    match ArchiveRoot::new(target.join(".claude").join("collab")) {
        Ok(_) => r.check(
            "落点在 .claude 内被拒",
            false,
            "竟然允许往 agent 配置目录写档",
        ),
        Err(e) => r.check(
            "落点在 .claude 内被拒",
            e.to_string().contains("agent 配置目录"),
            e.to_string(),
        ),
    }
    match Store::<RolesFile>::open(root.clone(), "../escape.json") {
        Ok(_) => r.check("档名里的 .. 被拒", false, "可以写到目录外"),
        Err(e) => r.check(
            "档名里的 .. 被拒",
            e.to_string().contains("非法"),
            e.to_string(),
        ),
    }
    let second = Store::<RolesFile>::open(root.clone(), "roles.json");
    r.check(
        "同进程第二个实例开同一个档被拒（按路径仲裁）",
        matches!(&second, Err(e) if e.to_string().contains("写所有权")),
        format!("{:?}", second.as_ref().err()),
    );
    drop(second);
    drop(roles_store);
    let reopened = Store::<RolesFile>::open(root.clone(), "roles.json");
    r.check(
        "实例释放后同一路径可再开",
        reopened.is_ok(),
        format!("{:?}", reopened.err()),
    );

    // --- 15. 角色定义文件（frontmatter 载体）-------------------------------
    let roles_dir = target.join("roles_probe");
    std::fs::create_dir_all(&roles_dir).expect("建角色目录应成功");
    std::fs::write(
        roles_dir.join("code-review--aaaaaaaa.md"),
        "---\nname: 代码审查\ndescription: 看 diff 只报真问题\ncolor: cyan\nmodel: glm5\n---\n你是代码审查者，只看改动面。\n第二行不该进描述。\n",
    )
    .expect("写角色文件应成功");
    // 同 slug 不同 id：这两个名字在旧一代里会撞成同一个文件名（`a b` / `a_b`）。
    let id_a = RoleId::generate();
    let id_b = RoleId::generate();
    let file_a = role_filename("a b", id_a.as_str());
    let file_b = role_filename("a_b", id_b.as_str());
    r.check(
        "「a b」与「a_b」生成的文件名不同（带 id 段）",
        file_a != file_b,
        format!("{file_a} vs {file_b}"),
    );
    std::fs::write(roles_dir.join(&file_a), "---\nname: a b\n---\n正文 A\n").expect("写档应成功");
    std::fs::write(roles_dir.join(&file_b), "---\nname: a_b\n---\n正文 B\n").expect("写档应成功");

    let loaded = load_roles_dir(&roles_dir);
    r.check(
        "三个角色文件全加载、零拒绝",
        loaded.roles.len() == 3 && loaded.errors.is_empty(),
        format!("{}；拒绝：{:?}", loaded.summary(), loaded.errors),
    );
    let ids: Vec<String> = loaded
        .roles
        .iter()
        .map(|role| role.id.to_string())
        .collect();
    let mut sorted_ids = ids.clone();
    sorted_ids.sort();
    sorted_ids.dedup();
    r.check(
        "名字相近的角色各自独立主键",
        sorted_ids.len() == 3,
        format!("id 有重复：{ids:?}"),
    );
    let reviewer = loaded
        .roles
        .iter()
        .find(|role| role.name == "代码审查")
        .cloned();
    if let Some(reviewer) = reviewer {
        r.check(
            "正文成人设、frontmatter 给元数据、color/model 落位",
            reviewer.persona.starts_with("你是代码审查者")
                && reviewer.description == "看 diff 只报真问题"
                && reviewer.color == RoleColor::Cyan
                && reviewer.model.as_deref() == Some("glm5")
                && reviewer.builtin,
            format!("{reviewer:?}"),
        );
    } else {
        r.check(
            "正文成人设、frontmatter 给元数据、color/model 落位",
            false,
            "没找到「代码审查」",
        );
    }
    let no_desc = parse_role_file(
        Path::new("x.md"),
        "---\nname: 无描述\n---\n第一行是描述\n后面还有\n",
    )
    .expect("无 description 不该失败");
    r.check(
        "缺 description 时回落正文首行且只取首行",
        no_desc.description == "第一行是描述",
        no_desc.description.clone(),
    );

    let bad_dir = target.join("roles_bad");
    std::fs::create_dir_all(&bad_dir).expect("建目录应成功");
    let bad_cases: [(&str, &str, &str); 5] = [
        ("nofm.md", "name: x\n正文\n", "frontmatter"),
        ("unclosed.md", "---\nname: x\n正文\n", "frontmatter"),
        (
            "unknownkey.md",
            "---\nname: x\nperson: y\n---\n正文\n",
            "支持的键",
        ),
        ("emptybody.md", "---\nname: x\n---\n   \n", "正文为空"),
        (
            "badcolor.md",
            "---\nname: x\ncolor: magenta\n---\n正文\n",
            "色板名单",
        ),
    ];
    for (name, text, want) in bad_cases {
        let path = bad_dir.join(name);
        std::fs::write(&path, text).expect("写坏档应成功");
        match parse_role_file(&path, text) {
            Ok(_) => r.check(&format!("{name} 应被拒"), false, "竟然加载成功"),
            Err(error) => {
                let reason = error.to_string();
                let named = reason.contains(name);
                let explained = reason.contains(want);
                r.check(
                    &format!("{name} 被拒且原因可指认可展示"),
                    named && explained,
                    format!("原因里没带文件名或没含「{want}」：{reason}"),
                );
            }
        }
    }
    let bad_outcome = load_roles_dir(&bad_dir);
    r.check(
        "整目录加载逐条计数，坏文件被拒但不吞",
        bad_outcome.roles.is_empty() && bad_outcome.errors.len() == 5,
        bad_outcome.summary(),
    );
    r.check(
        "加载结论自带「拒绝了几条」（降级可见）",
        bad_outcome.summary().contains("拒绝 5 个"),
        bad_outcome.summary(),
    );

    let missing = load_roles_dir(&target.join("never_created"));
    r.check(
        "目录不存在 = 空结果而非错误（首次运行是正常态）",
        missing.roles.is_empty() && missing.errors.is_empty(),
        missing.summary(),
    );
    let again = load_roles_dir(&roles_dir);
    r.check(
        "同目录两次加载顺序稳定（按文件名，不靠 readdir 乱序）",
        again
            .roles
            .iter()
            .map(|role| role.name.clone())
            .eq(loaded.roles.iter().map(|role| role.name.clone())),
        "两次顺序不同，UI 会闪",
    );
    let palette_from_file = palette_names();
    r.check(
        "色名名单与色板枚举同源同序",
        palette_from_file.len() == ROLE_COLORS.len()
            && palette_from_file
                .iter()
                .zip(ROLE_COLORS.iter())
                .all(|(name, color)| *name == format!("{color:?}").to_lowercase()),
        format!("{palette_from_file:?}"),
    );
    r.check(
        "slug 只用于文件名：中文保留、符号折叠、空名回落",
        slugify("代码 审查") == "代码-审查"
            && slugify("a b__c") == "a-b-c"
            && slugify("   ") == "role",
        format!(
            "{} / {} / {}",
            slugify("代码 审查"),
            slugify("a b__c"),
            slugify("   ")
        ),
    );

    // --- 16. persona 拼装语义（注入的「拼什么」这一半）----------------------
    let mut bare = Role::create(NewRole {
        name: "代码审查".into(),
        description: "看 diff 只报真问题".into(),
        persona: "你是代码审查者。".into(),
        model: None,
        color: RoleColor::Cyan,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    })
    .expect("构造角色应成功");
    let body = persona_body(&bare);
    r.check(
        "注入正文三段齐备且顺序是 名·描述·人设",
        body.starts_with("[Panel 角色 · 代码审查] 能力定位：看 diff 只报真问题\n你是代码审查者")
            || (body.contains("[Panel 角色 · 代码审查]")
                && body.contains("能力定位：")
                && body.find("能力定位：").unwrap() < body.find("你是代码审查者").unwrap_or(0)),
        format!("正文形状不对：{body:?}"),
    );
    // 走档读回来的 Role 不经构造校验（手改/坏档），所以空描述这条路必须能走。
    bare.description = String::new();
    let body_no_desc = persona_body(&bare);
    r.check(
        "描述为空时不写「能力定位：」空值行",
        !body_no_desc.contains("能力定位：") && body_no_desc.contains("代码审查"),
        format!("{body_no_desc:?}"),
    );
    bare.description = "看 diff 只报真问题".into();

    let (prompt_sys, sp) = apply(
        Some(&Persona {
            role_name: bare.name.clone(),
            body: persona_body(&bare),
            channel: PersonaChannel::SystemPrompt,
        }),
        "任务正文",
    );
    r.check(
        "system prompt 通道下任务正文逐字不动",
        prompt_sys == "任务正文" && sp.as_deref() == Some(persona_body(&bare).as_str()),
        format!("prompt={prompt_sys:?} sp={sp:?}"),
    );
    let (prompt_pre, sp_pre) = apply(
        Some(&Persona {
            role_name: bare.name.clone(),
            body: persona_body(&bare),
            channel: PersonaChannel::Preamble,
        }),
        "任务正文",
    );
    r.check(
        "正文前置通道：人设在前、恰好空一行接任务、system prompt 为空",
        prompt_pre.starts_with("[Panel 角色 ·")
            && prompt_pre.ends_with("\n\n任务正文")
            && !prompt_pre.contains("\n\n\n")
            && sp_pre.is_none(),
        format!("{prompt_pre:?}"),
    );
    r.check(
        "正文前置不吞任务原文",
        prompt_pre.contains("任务正文")
            && persona_body(&bare).chars().count() < prompt_pre.chars().count(),
        "拼装后长度异常",
    );
    let (prompt_none, sp_none) = apply(None, "只有任务");
    r.check(
        "没带角色时两者都不动（不产生空头部）",
        prompt_none == "只有任务" && sp_none.is_none(),
        format!("{prompt_none:?} {sp_none:?}"),
    );

    for (channel, want) in [
        (PersonaChannel::SystemPrompt, "system prompt"),
        (PersonaChannel::Preamble, "正文前置"),
        (PersonaChannel::Unsupported, "无法注入"),
    ] {
        let spec = Persona {
            role_name: "代码审查".into(),
            body: persona_body(&bare),
            channel,
        };
        let notice = spec.notice();
        let named = notice.contains("代码审查");
        let scoped = match channel {
            // 可达的两条都要写明「改角色只影响之后开的会话」，否则用户会当场改人设等它生效。
            PersonaChannel::SystemPrompt | PersonaChannel::Preamble => {
                notice.contains("只影响之后开的会话")
            }
            PersonaChannel::Unsupported => true,
        };
        r.check(
            &format!("注入说明可见（{want}）"),
            named && notice.contains(want) && scoped,
            format!("缺角色名/缺通道词/缺生效范围：{notice}"),
        );
    }
    let via_from_role = Persona::from_role(&bare, PersonaChannel::Preamble);
    r.check(
        "from_role 与手写构造同源（角色名与正文一致）",
        via_from_role.role_name == bare.name && via_from_role.body == persona_body(&bare),
        "两条构造路径给出的正文不同",
    );
    // U2c：本地子 pane 没有 system prompt 槽。这条说明是「能力不足」的兜底文案，
    // 判据是它**绝不声称已经注入**——否则就是把静默失败换成谎报，比不提示更坏。
    let limitation = Persona::local_child_limitation();
    r.check(
        "本地子路径说明不谎报已注入（承认暂不注入 + 给出可用路径）",
        limitation.contains("暂不注入") && limitation.contains("--role"),
        limitation,
    );

    // --- 17. 子代理角色继承规则（U3b）--------------------------------------
    // 这条规则原先只能写在 UI 的 `match` 与注释里，而本仓不写单测 ⇒ 没人能验证它。
    // 挪到这里后，「显式 vs 继承」「可注入 vs 不可注入」的四种组合全部可执行。
    let none3 = ChildRoleDecision {
        inject: None,
        rejected: None,
        skipped: None,
    };
    let d = decide_child_role(
        ChildLaunchKind::ThirdPartyHarness,
        Some("审查".into()),
        Some("文档".into()),
    );
    r.check(
        "显式指定的角色优先，不被继承值覆盖",
        d.inject.as_deref() == Some("审查") && d.rejected.is_none() && d.skipped.is_none(),
        format!("{d:?}"),
    );
    let d = decide_child_role(
        ChildLaunchKind::OzEmbedded,
        Some("审查".into()),
        Some("文档".into()),
    );
    r.check(
        "显式 + 路径不支持 → rejected（绝不悄悄退化成继承的角色）",
        d.rejected.as_deref() == Some("审查") && d.inject.is_none() && d.skipped.is_none(),
        format!("{d:?}"),
    );
    let d = decide_child_role(
        ChildLaunchKind::ThirdPartyHarness,
        None,
        Some("文档".into()),
    );
    r.check(
        "继承 + 路径支持 → inject",
        d.inject.as_deref() == Some("文档") && d.rejected.is_none(),
        format!("{d:?}"),
    );
    let d = decide_child_role(ChildLaunchKind::OzEmbedded, None, Some("文档".into()));
    r.check(
        "继承 + 路径不支持 → skipped 而非 rejected（否则带角色的主会话会丧失 spawn Oz 子代理的能力）",
        d.skipped.as_deref() == Some("文档") && d.rejected.is_none() && d.inject.is_none(),
        format!("{d:?}"),
    );
    let d = decide_child_role(ChildLaunchKind::Remote, None, Some("文档".into()));
    r.check(
        "远端路径同样只跳过、不注入",
        d.skipped.as_deref() == Some("文档") && d.inject.is_none(),
        format!("{d:?}"),
    );
    r.check(
        "既没显式也没继承 → 三个槽全空（无角色时零行为差异）",
        decide_child_role(ChildLaunchKind::ThirdPartyHarness, None, None) == none3
            && decide_child_role(ChildLaunchKind::OzEmbedded, None, None) == none3,
        "不该产出任何角色决定",
    );
    r.check(
        "可注入性只有第三方 harness 一条为真",
        ChildLaunchKind::ThirdPartyHarness.supports_persona_injection()
            && !ChildLaunchKind::OzEmbedded.supports_persona_injection()
            && !ChildLaunchKind::Remote.supports_persona_injection(),
        "能力边界判错",
    );

    // --- 18. 名字寻址规则（U4）---------------------------------------------
    // token 优先 / 名字回退 / 同名先到先得 / 未命中——四条全在纯函数里可执行，
    // 不需要真起 send_message 的 IO 链（本仓不写单测，这是唯一可执行证据）。
    let roster = vec![
        ("审查".to_owned(), "tok-a".to_owned()),
        ("审查".to_owned(), "tok-b".to_owned()),
        ("文档".to_owned(), "tok-c".to_owned()),
    ];
    let known = ["tok-a", "tok-b", "tok-c"];
    let resolve_direct = |key: &str| known.contains(&key).then(|| key.to_owned());
    let resolve_token = resolve_direct;
    let resolved = resolve_agent_addresses(
        &[
            "tok-c".to_owned(),
            "审查".to_owned(),
            "文档".to_owned(),
            "幽灵".to_owned(),
        ],
        &roster,
        resolve_direct,
        resolve_token,
    );
    r.check(
        "地址本身就是 token 时直连，不被同名条目覆盖",
        resolved[0].as_deref() == Ok("tok-c"),
        format!("{:?}", resolved[0]),
    );
    r.check(
        "名字回退命中，且同名先到先得（第一个_entries 赢）",
        resolved[1].as_deref() == Ok("tok-a"),
        format!("{:?}", resolved[1]),
    );
    r.check(
        "另一个名字回退到自己的 token",
        resolved[2].as_deref() == Ok("tok-c"),
        format!("{:?}", resolved[2]),
    );
    r.check(
        "未命中返回原地址，由调用方报可见错误（不静默丢弃）",
        resolved[3].as_ref() == Err(&"幽灵".to_owned()),
        format!("{:?}", resolved[3]),
    );
    // 名字归一化与 RunAgents 去重同一口径：trim + 小写，大小写/空白不产生两套身份。
    let resolved = resolve_agent_addresses(
        &["  审查  ".to_owned()],
        &roster,
        resolve_direct,
        resolve_token,
    );
    r.check(
        "名字寻址 trim + 小写归一化，与 RunAgents 去重同口径",
        resolved[0].as_deref() == Ok("tok-a"),
        format!("{:?}", resolved[0]),
    );

    // --- 19. 群文件式载体（U4b）-------------------------------------------
    let groups_dir = target.join("groups_probe");
    std::fs::create_dir_all(&groups_dir).expect("建群目录应成功");
    let gid = GroupId::generate();
    let good = format!(
        "---\nid: {}\nname: 代码评审群\ncwd: /tmp/repo\nmembers: tok-a, tok-b\n---\n",
        gid.as_str()
    );
    let good_path = groups_dir.join(group_filename("代码评审群", gid.as_str()));
    std::fs::write(&good_path, &good).expect("写群文件应成功");
    let parsed = parse_group_file(&good_path, &good);
    r.check(
        "群文件真解析：id/name/cwd 保留、两名成员按序加入",
        parsed.as_ref().is_ok_and(|g| {
            g.id == gid
                && g.display_name == "代码评审群"
                && g.cwd == "/tmp/repo"
                && g.members.len() == 2
                && g.members[0].agent_id.as_str() == "tok-a"
                && g.members[1].agent_id.as_str() == "tok-b"
        }),
        format!("{parsed:?}"),
    );
    // 同 slug 不同 id：旧一代 sanitize 碰撞（a b / a_b）在结构上不存在。
    let id_a = GroupId::generate();
    let id_b = GroupId::generate();
    let f_a = group_filename("a b", id_a.as_str());
    let f_b = group_filename("a_b", id_b.as_str());
    r.check(
        "群文件名带 id8，「a b」与「a_b」slug 相同也不撞档",
        // slug 相同是**预期**（名字归一成 a-b），防碰撞全靠 id8 段——
        // 这正是旧一代 sanitize 事故的修法，不是断言两者该不同。
        f_a != f_b && group_slugify("a b") == group_slugify("a_b"),
        format!("{f_a} vs {f_b}"),
    );
    // 坏档：未知键必须带原因，不许静默跳过。
    let bad_path = groups_dir.join("bad--00000000.md");
    std::fs::write(
        &bad_path,
        "---\nid: x\nname: 坏群\ncwd: /tmp\nperson: y\n---\n",
    )
    .expect("写坏群文件应成功");
    let loaded = load_groups_dir(&groups_dir);
    r.check(
        "群目录扫描：好档加载、坏档逐条带原因、拒绝计数可见",
        loaded.groups.len() == 1
            && loaded.errors.len() == 1
            && loaded.errors[0].reason.contains("未知 frontmatter 键")
            && loaded.summary().contains("拒绝 1 个"),
        loaded.summary(),
    );
    // 重复成员必须被拒（契约的 add_member 返回 Already，而不是静默加两份）。
    let dup = format!(
        "---\nid: {}\nname: 重复成员\ncwd: /tmp\nmembers: tok-a, tok-a\n---\n",
        GroupId::generate().as_str()
    );
    r.check(
        "群文件里重复成员去重：契约返回 Already，不静默加两份",
        // U0 定稿的语义是 `add_member` 对重复返回 Ok(Already) 且不新增，
        // 不是 Err——这里校验「最终只有一个 tok-a」，别误判成要报错。
        parse_group_file(&bad_path, &dup)
            .is_ok_and(|g| g.members.len() == 1 && g.members[0].agent_id.as_str() == "tok-a"),
        format!("{:?}", parse_group_file(&bad_path, &dup)),
    );

    // 群成员（手填 agentId）就是 send_message 的主货币：解析出的成员 id 必须能
    // 直接走 token 直查命中，不依赖名字回退、也不需要一个不存在的身份体系。
    if let Ok(g) = parse_group_file(&good_path, &good) {
        let member_tokens: Vec<String> = g
            .members
            .iter()
            .map(|m| m.agent_id.as_str().to_owned())
            .collect();
        let known = ["tok-a", "tok-b", "tok-c"];
        let resolve_direct = |key: &str| known.contains(&key).then(|| key.to_owned());
        let resolved = resolve_agent_addresses(&member_tokens, &[], resolve_direct, |_| None);
        r.check(
            "群文件手填成员 id 直接被 send_message 的 token 直查命中（群是真生产者）",
            resolved.iter().all(|target| target.is_ok()) && resolved[0].as_deref() == Ok("tok-a"),
            format!("{resolved:?}"),
        );
    } else {
        r.check(
            "群成员可寻址（前提：群文件解析成功）",
            false,
            "上一条解析已失败",
        );
    }

    // --- 20. 群写路径：往返无损 + 原子落盘 + 拒绝不可编码（U4c 前置）------
    let rt_dir = target.join("groups_write");
    let mut rt = Group::new("评审群", "/repo/a").expect("建群应成功");
    rt.add_member(agent("tok-x")).expect("加成员应成功");
    rt.add_member(agent("tok-y")).expect("加成员应成功");
    let written = write_group_file(&rt_dir, &rt);
    r.check(
        "写群文件返回落盘路径且文件真存在",
        written.as_ref().is_ok_and(|p| p.exists()),
        format!("{written:?}"),
    );
    let back = load_groups_dir(&rt_dir);
    r.check(
        "写→扫→读 往返：id/name/cwd/成员全等",
        back.groups.len() == 1
            && back.groups[0].id == rt.id
            && back.groups[0].display_name == "评审群"
            && back.groups[0].cwd == "/repo/a"
            && back.groups[0]
                .members
                .iter()
                .map(|m| m.agent_id.as_str())
                .collect::<Vec<_>>()
                == vec!["agent-tok-x", "agent-tok-y"],
        back.summary(),
    );
    // 临时档不能污染扫描：写完目录里不该有 .md.tmp 被当成群档读进来。
    r.check(
        "原子写不留 .tmp 被扫描误读",
        back.groups.len() == 1 && std::fs::read_dir(&rt_dir).map(|rd| rd.count()).unwrap_or(0) == 1,
        format!(
            "目录项 {:?}",
            std::fs::read_dir(&rt_dir).map(|rd| rd.count()).ok()
        ),
    );
    // 不可编码值必须写侧拒绝，而不是写下去赌读侧坏档。
    let mut nl = Group::new("坏\n名", "/repo").expect("建群应成功");
    nl.display_name = "坏\n名".into();
    r.check(
        "群名含换行在写侧被拒（不产出加载不了的档）",
        render_group_file(&nl).is_err(),
        "换行群名竟然写出来了",
    );
    let mut comma = Group::new("群", "/repo").expect("建群应成功");
    comma
        .add_member(AgentId::build("a,b").expect("id 构造应成功"))
        .expect("加成员应成功");
    r.check(
        "成员 id 含逗号在写侧被拒（不与 members 分隔符撞车）",
        render_group_file(&comma).is_err(),
        "含逗号成员竟然写出来了",
    );

    // --- 20b. 角色写路径：往返无损 + 原子落盘 + 拒绝不可编码（＋新建角色前置）------
    let role_rt_dir = target.join("roles_write");
    let rt_role = Role::create(NewRole {
        name: "评审员".into(),
        description: "盯 diff".into(),
        persona: "你是严格的代码评审员。".into(),
        model: Some("gpt-5".into()),
        color: RoleColor::Blue,
        magpie_route: None,  // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: true,
    })
    .expect("建角色应成功");
    let role_written = write_role_file(&role_rt_dir, &rt_role);
    r.check(
        "写角色文件返回落盘路径且文件真存在",
        role_written.as_ref().is_ok_and(|p| p.exists()),
        format!("{role_written:?}"),
    );
    let role_back = load_roles_dir(&role_rt_dir);
    r.check(
        "角色写→扫→读 往返：name/description/persona/model/color 全等（id 由 create 重生成，主键在文件名 id8 段）",
        role_back.roles.len() == 1
            && role_back.roles[0].name == "评审员"
            && role_back.roles[0].description == "盯 diff"
            && role_back.roles[0].persona == "你是严格的代码评审员。"
            && role_back.roles[0].model.as_deref() == Some("gpt-5")
            && role_back.roles[0].color == RoleColor::Blue,
        role_back.summary(),
    );
    r.check(
        "角色原子写不留 .tmp 被扫描误读",
        role_back.roles.len() == 1
            && std::fs::read_dir(&role_rt_dir)
                .map(|rd| rd.count())
                .unwrap_or(0)
                == 1,
        format!(
            "目录项 {:?}",
            std::fs::read_dir(&role_rt_dir).map(|rd| rd.count()).ok()
        ),
    );
    let mut bad_role = rt_role.clone();
    bad_role.name = "坏\n名".into();
    r.check(
        "角色名含换行在写侧被拒（不产出加载不了的档）",
        render_role_file(&bad_role).is_err(),
        "换行角色名竟然写出来了",
    );

    // --- 汇总 ---------------------------------------------------------------
    println!();
    println!("通过 {} 项，失败 {} 项", r.pass, r.fail);
    println!(
        "本工具未覆盖（须在后续单元实测）：视觉验收、真实会话端到端、跨进程锁、并发写；图片头像单元已按 panel 上游结论砍掉，不再校验。"
    );
    if r.fail > 0 {
        std::process::exit(1);
    }
}

fn reloaded_to_names(load: &Load<GroupsFile>) -> Option<Vec<String>> {
    match load {
        Load::Loaded(file) => Some(
            file.groups
                .values()
                .map(|g| g.display_name.clone())
                .collect(),
        ),
        Load::NotFound | Load::Corrupt { .. } => None,
    }
}

/// 目录里不应留下 `.tmp-*`。
fn read_dir_absent_tmp(dir: &Path) -> (bool, Vec<String>) {
    let mut names = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (false, vec!["目录读不了".to_owned()]);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(".tmp-") {
            names.push(name);
        }
    }
    (names.is_empty(), names)
}

/// 非 unix 目标一律视为"不适用"而不是失败，避免把平台差异记成缺陷。
#[cfg(unix)]
fn unix_mode_is(path: &Path, want: u32) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o777 == want)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn unix_mode_is(_path: &Path, _want: u32) -> bool {
    true
}
