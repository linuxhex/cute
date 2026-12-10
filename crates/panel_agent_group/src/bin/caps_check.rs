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
    AgentId, GROUP_MESSAGE_MAX, Group, GroupId, GroupMatch, GroupMessage, Membership, NewRole,
    ROLE_COLORS, Role, RoleColor, RoleId, THREAD_MESSAGE_CAP, Task, TaskBoard, TaskId, TaskStatus,
    canonical_cwd, color_for_identity, group_for, identity_key,
};
use panel_agent_group::error::ContractError;
use panel_agent_group::groups_file::{
    group_filename, load_groups_dir, parse_group_file, render_group_file, slugify as group_slugify,
    write_group_file,
};
use panel_agent_group::messages_file::{
    append_message, is_thread_name_safe, list_threads, load_thread, render_message_line,
    thread_filename, thread_path,
};
use panel_agent_group::persona::{
    ChildLaunchKind, ChildRoleDecision, Persona, PersonaChannel, apply, decide_child_role,
    persona_body, resolve_agent_addresses,
};
use panel_agent_group::roles_file::{
    ID_SHORT, is_legacy_truncated_id, load_roles_dir, palette_names, parse_role_file,
    raw_frontmatter_id, render_role_file, role_filename, slugify, write_role_file,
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
        eprintln!("用法：caps_check <一个空目录>          # 跑闸口（只在空目录里造数据）");
        eprintln!("      caps_check --probe <已有载体目录>         # 只读体检存量数据，不计入闸口");
        eprintln!(
            "      caps_check --repair <载体根目录> [--apply]  # 回填存量档到当前口径，缺省 dry-run"
        );
        std::process::exit(2);
    };
    // `--probe`：给**已有**载体目录做只读体检。为什么需要它——闸口段只能在空目录里造数，
    // 于是「实盘存量档能不能被现口径读回来」这件事没有命令能回答，只能靠人肉 cat + 读源码。
    // 存量能不能读正是「谁是真相」收口的前置条件（收口方向取决于要搬多少数据），
    // 所以这里补一个绝不写盘的观测口：只 `load_*` / `thread_path`，
    // **刻意不调用 `load_thread`**（它遇坏行会写 `.corrupt-<ts>` 备份，那是写操作）。
    if target == "--probe" {
        let Some(dir) = argv.next() else {
            eprintln!("用法：caps_check --probe <已有载体目录>");
            std::process::exit(2);
        };
        probe_existing(&PathBuf::from(dir));
        return;
    }
    // `--repair`：把存量档**回填**成当前载体口径（默认只说不动，`--apply` 才落盘）。
    // 为什么需要一个会写的体检口：读侧收拢（`load_*_dir` 去重）只保证「界面看到的是两个群」，
    // 修不掉数据本身——那 7 个没有 `id:` 的角色档仍然每次扫描换主键（落色抖、bindings 指空），
    // 旧的裸名群档仍然躺在目录里等着被下一次改名盖错位置。不回填就等于把缺陷永久留在盘上。
    // 纪律：只写"我们刚完整读通的那条"（解析失败的档一律不碰），删旧档只在
    // **新档写成功且旧档主键与新档相同**时发生——主键不同的两条是两个群，谁也不许替用户删。
    if target == "--repair" {
        let Some(dir) = argv.next() else {
            eprintln!("用法：caps_check --repair <载体根目录> [--apply]   # 缺省为 dry-run");
            std::process::exit(2);
        };
        let apply = argv.any(|a| a == "--apply");
        repair_existing(&PathBuf::from(dir), apply);
        return;
    }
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
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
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
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("角色名 81 字拒", too_long);

    let persona_over = Role::create(NewRole {
        name: "ok".into(),
        description: "x".into(),
        persona: "p".repeat(8_001),
        model: None,
        color: RoleColor::Red,
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
        builtin: false,
    });
    r.check_rejected("人设正文 8001 字拒", persona_over);

    let empty_name = Role::create(NewRole {
        name: "   ".into(),
        description: "x".into(),
        persona: "x".into(),
        model: None,
        color: RoleColor::Red,
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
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
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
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

    // --- 7. 座位：本段随 SeatBoard 死层一并删除（OMJF-00000 改判 A）-----------
    // 原 6 项全在测 SeatBoard 自身的上限/去重/降级/移除——即「自己造数自己验」，
    // app 层零消费者，正是 plan.md R-1 点名的死层机制：caps_check 全绿也证明不了有生产者。
    // 座位语义（钉住 + 手动序）的真链在左栏 roster_order.json / roster_pins.json，
    // 由 gui_drive 的 U23/S14 等腿实测覆盖，不在本工具重复校验。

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
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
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
        magpie_route: None, // HEAD 加字段时漏改本 bin，这里补齐（无路由=跟随默认）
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

    // --- 21. 群的归属判据：realpath 后的 cwd + 成员表，歧义不许静默选第一个 ------
    // 旧运行时用「反扫成员表 `.find(|g| g.members … )`」定归属：一个 agent 同属两群时，
    // 只有读盘序第一个群拿到路由权，第二个群的接力**永久失败**。运行时侧已改调
    // `group_for`（位置：`app/src/ai/blocklist/orchestration_events.rs` 里
    // `strip_handoff_and_validate` 取 `source_group` 那一段；caps 是本 crate 内的工具，
    // 读不到 app 源码，所以这里钉的是它所依赖的四条判据本身）。
    // 触发这次修正的是真实数据：`前端小组`(claude,qoder,trae) 与 `单人组`(qoder) 共含
    // `qoder`，两群 cwd 分别写成 `…/Study/Panel` 与 `…/Study/panel`——APFS 大小写不敏感，
    // `stat -f "%i"` 确认同一个 inode。字符串判等给出「两个群」，realpath 判定给出
    // 「一个目录上的歧义」，后者才是可以显式报错的东西。
    let own_root = target.join("own");
    let own_a = own_root.join("a");
    let own_b = own_root.join("b");
    std::fs::create_dir_all(&own_a).expect("建归属目录 a 应成功");
    std::fs::create_dir_all(&own_b).expect("建归属目录 b 应成功");
    let a_plain = own_a.display().to_string();
    let b_plain = own_b.display().to_string();
    // 同一个目录的四种拼写：原文、尾斜杠、`./`、`.`。
    let a_spellings = [
        a_plain.clone(),
        format!("{a_plain}/"),
        format!("{}/./a", own_root.display()),
        format!("{a_plain}/."),
    ];
    let a_canon = canonical_cwd(&a_plain);
    r.check(
        "canonical_cwd：同一目录的多种拼写归一到同一个值（尾斜杠 / ./ / 尾 .）",
        a_spellings.iter().all(|s| canonical_cwd(s) == a_canon) && a_spellings.len() == 4,
        format!("{a_canon:?} vs {a_spellings:?}"),
    );
    r.check(
        "canonical_cwd：路径不存在时退回「去尾斜杠的原串」，不 panic 也不清空",
        canonical_cwd("/definitely/not/here/") == "/definitely/not/here"
            && canonical_cwd("   ").is_empty(),
        format!(
            "{:?} / {:?}",
            canonical_cwd("/definitely/not/here/"),
            canonical_cwd("   ")
        ),
    );
    // 符号链接：两条**字符串不同、目录相同**的路径。这就是 Panel/panel 那对值的等价物，
    // 区别是它可以跨平台造出来。
    #[cfg(unix)]
    let link_ok = {
        let link = own_root.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&own_a, &link).is_ok()
            && canonical_cwd(&link.display().to_string()) == a_canon
    };
    #[cfg(not(unix))]
    let link_ok = true;
    r.check(
        "canonical_cwd：换名不换目录（symlink 与目标归一到同一值 → 同目录是可判定事实）",
        link_ok,
        "symlink 归一后与目标不同，归属判据会把它当成另一个目录",
    );

    let qoder = agent("qoder");
    let mut g_front = Group::new("前端小组", &a_plain).expect("建群应成功");
    g_front.add_member(agent("claude")).expect("加成员应成功");
    g_front.add_member(qoder.clone()).expect("加成员应成功");
    let mut g_solo = Group::new("单人组", &a_spellings[2]).expect("建群应成功");
    g_solo.add_member(qoder.clone()).expect("加成员应成功");
    let mut g_back = Group::new("后端小组", &b_plain).expect("建群应成功");
    g_back.add_member(qoder.clone()).expect("加成员应成功");

    // ① 同目录两群 → 必须是 Ambiguous，且把两个群名都列出来。
    let both = group_for([&g_front, &g_solo], qoder.as_str(), Some(&a_plain));
    r.check(
        "一个 agent 在同目录的两个群里 → 归属是 Ambiguous，不是「读盘序第一个」",
        matches!(&both, GroupMatch::Ambiguous(v) if v.len() == 2)
            && both.names().contains(&"前端小组")
            && both.names().contains(&"单人组")
            && both.clone().found().is_none(),
        format!("{both:?}"),
    );
    // ② 调过来的顺序也必须一样是 Ambiguous（`Found` 分支的顺序无关性见 ③）。
    let both_rev = group_for([&g_solo, &g_front], qoder.as_str(), Some(&a_plain));
    r.check(
        "歧义判定与群在数组里的顺序无关（换成 [单人组, 前端小组] 仍报歧义）",
        matches!(&both_rev, GroupMatch::Ambiguous(v) if v.len() == 2),
        format!("{both_rev:?}"),
    );
    // ③ 两群含同一 agent 但各占一个目录 → cwd 唯一命中，且**与数组顺序无关**。
    let by_dir = group_for([&g_back, &g_front], qoder.as_str(), Some(&a_plain));
    let by_dir_rev = group_for([&g_front, &g_back], qoder.as_str(), Some(&a_plain));
    r.check(
        "跨目录时用 cwd 定归属：两种数组顺序都命中同一个群（证明不是取第一个）",
        by_dir.clone().found().is_some_and(|g| g.id == g_front.id)
            && by_dir_rev
                .clone()
                .found()
                .is_some_and(|g| g.id == g_front.id),
        format!("{by_dir:?} / {by_dir_rev:?}"),
    );
    // ④ 拿不到会话目录时退回成员表，但**歧义照旧要报**（不许退化成挑第一个）。
    let no_cwd = group_for([&g_front, &g_back], qoder.as_str(), None);
    r.check(
        "cwd 缺失（None）时退回成员表：多群命中仍然 Ambiguous",
        matches!(&no_cwd, GroupMatch::Ambiguous(v) if v.len() == 2),
        format!("{no_cwd:?}"),
    );
    // ⑤ 给了目录但没一个群占它 → 退回成员表。这是**有意**的放宽：若严格按
    //    「目录不符即无群」判，`strip_handoff_and_validate` 会走「非群会话」分支
    //    把同群闸整个跳过，那是拿归属修正在换一条更松的闸。唯一成员命中要给 Found。
    let stray = group_for([&g_front], qoder.as_str(), Some("/no/such/group/dir"));
    r.check(
        "会话目录谁都不占时退回成员表判定（唯一命中给 Found，绝不因此旁挂同群闸）",
        stray.clone().found().is_some_and(|g| g.id == g_front.id),
        format!("{stray:?}"),
    );
    r.check(
        "agent 不在任何群里 → None（不给一个「看起来像」的群）",
        group_for([&g_front, &g_solo, &g_back], "agent-nobody", Some(&a_plain)) == GroupMatch::None,
        "未命中竟然也返回了群",
    );
    r.check(
        "Group::owns_cwd 与 group_for 用同一个归一函数（判据不会两处各写一份）",
        g_front.owns_cwd(&a_spellings[1]) && !g_front.owns_cwd(&b_plain),
        "owns_cwd 的归一口径与 group_for 不一致",
    );

    // --- 22. 群消息载体：`threads/<thread_id>.jsonl` 的追加日志语义 --------------
    // 这一节钉的是「第二批 UI 消费前载体必须先自证」的四件事：档名只从主键来
    // （改名不孤史）、坏行判坏且备份、上限拒写不丢历史、未知字段容忍不锁死线程。
    // 消费者（UI/运行时）本轮刻意不接：**没有消费者的载体是死层**，所以这里必须由
    // caps 当真读写一遍（位置：`crates/panel_agent_group/src/messages_file.rs`）。
    let th_dir = target.join("threads");
    let mut th_group = Group::new("前端小组", "/repo/fe").expect("建消息测试群应成功");
    th_group.add_member(agent("claude")).expect("加成员应成功");
    let th_dir_absent = target.join("threads_absent");
    let absent = load_thread(&th_dir_absent, &th_group);
    r.check(
        "线程目录不存在 = 空结果而不是错误（群里还没说过话是正常态）",
        absent.messages.is_empty() && absent.errors.is_empty() && absent.backup.is_none(),
        absent.summary(),
    );
    // 档名只从主键来：群名、群目录都不参与，因此改名之后路径不变。
    let before_rename = thread_path(&th_dir, &th_group).expect("档路径应合法");
    let renamed = {
        let mut g = th_group.clone();
        g.rename("前端小组-改").expect("群改名应成功");
        thread_path(&th_dir, &g).expect("改名后档路径仍应合法")
    };
    r.check(
        "档名 = thread_id（= 群主键），群改名后历史仍挂在同一档上（换名不孤史）",
        thread_filename(th_group.thread_id().as_str()) == format!("{}.jsonl", th_group.id)
            && before_rename == renamed
            && !before_rename
                .file_name()
                .map(|n| n.to_string_lossy().contains("前端"))
                .unwrap_or(true),
        format!("{} vs {}", before_rename.display(), renamed.display()),
    );
    let unsafe_id = {
        let mut g = th_group.clone();
        g.id = GroupId::build("../../escape").expect("id 构造本身应通过（身份层不拦路径字符）");
        g
    };
    let escaped = thread_path(&th_dir, &unsafe_id);
    r.check(
        "群主键含 `..`/`/` 时 thread_path 返回 Err（不给调用方可用的越界路径）",
        escaped.is_err()
            && escaped
                .as_ref()
                .err()
                .is_some_and(|e| !e.reason.is_empty() && e.reason.contains("档名")),
        format!("{escaped:?}"),
    );
    // 判据本身的边界要单钉：`is_thread_name_safe` 只保证**档名安全**（拦 `/`、`..`、
    // 空段、超长），不承担身份合法性——身份仍由 `GroupId` 自己管（见其文档）。
    r.check(
        "is_thread_name_safe 拦住目录分隔符 / 空段 / 首字符非字母数字 / 超长，放行 id 形态",
        !is_thread_name_safe("../x")
            && !is_thread_name_safe("a/b")
            && !is_thread_name_safe("-lead")
            && !is_thread_name_safe("")
            && !is_thread_name_safe(&"a".repeat(panel_agent_group::contract::ID_MAX + 1))
            && is_thread_name_safe(th_group.id.as_str())
            && is_thread_name_safe("grp-0001_x"),
        format!("真实群 id={}", th_group.id),
    );

    let m1 = GroupMessage::new(
        th_group.thread_id().clone(),
        agent("claude"),
        Some("前端开发".into()),
        "先看契约，再动 UI。",
    )
    .expect("第一条消息应合法");
    let p1 = append_message(&th_dir, &th_group, &m1);
    let m2 = GroupMessage::new(
        th_group.thread_id().clone(),
        agent("qoder"),
        None,
        "第一行\n第二行\n第三行",
    )
    .expect("第二条消息应合法");
    let p2 = append_message(&th_dir, &th_group, &m2);
    r.check(
        "追加两条消息落盘且返回真实路径",
        p1.as_ref().is_ok_and(|p| p.is_file()) && p2.as_ref().is_ok_and(|p| p.is_file()),
        format!("{p1:?} {p2:?}"),
    );
    let read_back = load_thread(&th_dir, &th_group);
    r.check(
        "读回顺序 = 追加序、字段全等、多行正文原样回来（JSON 转义吃下换行）",
        read_back.errors.is_empty()
            && read_back.messages.len() == 2
            && read_back.messages[0].body == "先看契约，再动 UI。"
            && read_back.messages[0].role_name.as_deref() == Some("前端开发")
            && read_back.messages[0].author == agent("claude")
            && read_back.messages[1].body == "第一行\n第二行\n第三行"
            && read_back.messages[1].role_name.is_none(),
        read_back.summary(),
    );
    r.check(
        "一条线程是一个档：追加不会把每条消息摊成一个文件",
        std::fs::read_dir(&th_dir).map(|rd| rd.count()).unwrap_or(0) == 1,
        format!(
            "目录项 {:?}",
            std::fs::read_dir(&th_dir).map(|rd| rd.count()).ok()
        ),
    );
    r.check(
        "线程档 0600 / 目录 0700（口径同 storage 与 session/store.ts:205-213）",
        std::fs::metadata(&th_dir).is_ok_and(|m| m.is_dir() && unix_mode_is(&th_dir, 0o700))
            && p1.as_ref().is_ok_and(|p| unix_mode_is(p, 0o600)),
        format!("dir={} file={:?}", th_dir.display(), p1.as_ref().ok()),
    );
    // 未知键必须容忍：这是 JSONL 与 frontmatter 载体**有意不同**的一处，
    // 若在这里判坏，将来任何一个版本多写一个字段就会把整条线程锁死（追加被拒）。
    {
        let path = p1.as_ref().expect("线程档应已存在");
        let line = format!(
            "{{\"id\":\"m-future\",\"thread_id\":\"{}\",\"author\":\"agent-future\",\
             \"role_name\":null,\"body\":\"带未知字段的一条\",\"created_at\":1,\
             \"future_field\":{{\"a\":1}}}}",
            th_group.id
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(line.as_bytes())
                    .and_then(|()| f.write_all(b"\n"))
            })
            .expect("手工追加应成功");
        let with_future = load_thread(&th_dir, &th_group);
        r.check(
            "行里出现未知字段仍可读回（与 frontmatter 的「未知键即坏档」有意相反）",
            with_future.errors.is_empty()
                && with_future.messages.len() == 3
                && with_future.messages[2].body == "带未知字段的一条",
            with_future.summary(),
        );
        r.check(
            "未知字段可读但不可写回：render→parse 往返不保留它（不假装支持双向）",
            render_message_line(&with_future.messages[2])
                .is_ok_and(|s| !s.contains("future_field")),
            "渲染结果里竟然还有未知字段",
        );
    }
    // 跨线程串档：行里的 thread_id 是别家的，读回来就是「别的群说过这话」。
    {
        let path = p1.as_ref().expect("线程档应已存在");
        let stray = "{\"id\":\"m-stray\",\"thread_id\":\"other-group\",\"author\":\"agent-x\",\"role_name\":null,\"body\":\"串档\",\"created_at\":2}\n";
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(stray.as_bytes())
            })
            .expect("手工追加应成功");
        let crossed = load_thread(&th_dir, &th_group);
        r.check(
            "行内 thread_id 与档名不符 → 判坏并整档备份（跨线程串档不混进上下文）",
            crossed.errors.iter().any(|e| e.reason.contains("不一致"))
                && crossed.backup.is_some()
                && crossed.messages.len() == 3
                && crossed.is_corrupt(),
            format!(
                "{} / {:?}",
                crossed.summary(),
                crossed.errors.first().map(|e| &e.reason)
            ),
        );
        let refused = append_message(&th_dir, &th_group, &m1);
        r.check(
            "坏行存在时追加被拒（不粘连新行），且原因里带备份去向",
            refused
                .as_ref()
                .err()
                .is_some_and(|e| e.reason.contains("拒绝追加") && e.line > 0)
                && load_thread(&th_dir, &th_group).messages.len() == 3,
            format!("{refused:?}"),
        );
        let backups = std::fs::read_dir(&th_dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
                    .count()
            })
            .unwrap_or(0);
        r.check(
            "损坏备份沿用 `.corrupt-<时间戳>` 口径，且是复制不是搬走（原档还在）",
            backups >= 1 && p1.as_ref().is_ok_and(|p| p.is_file()),
            format!("备份数 {backups}"),
        );
    }
    // 消息本体在契约侧的拒绝（空正文/超长/挂错线程）。
    r.check(
        "空正文与纯空白正文在契约侧被拒（不落一条空气）",
        GroupMessage::new(th_group.thread_id().clone(), agent("claude"), None, "   ").is_err(),
        "空白正文竟然合法",
    );
    r.check(
        "正文超过 GROUP_MESSAGE_MAX 被拒且原因带上下限",
        GroupMessage::new(
            th_group.thread_id().clone(),
            agent("claude"),
            None,
            &"字".repeat(GROUP_MESSAGE_MAX + 1),
        )
        .err()
        .is_some_and(|e| e.to_string().contains(&GROUP_MESSAGE_MAX.to_string())),
        "超长正文没被拒或原因不含上限",
    );
    let foreign = {
        let other = Group::new("别的群", "/repo/x").expect("建群应成功");
        GroupMessage::new(
            other.thread_id().clone(),
            agent("claude"),
            None,
            "写进别人线程",
        )
        .expect("消息本身应合法")
    };
    r.check(
        "消息归属的线程与目标群不符时拒写（一条消息只能属于一个群）",
        append_message(&th_dir, &th_group, &foreign)
            .err()
            .is_some_and(|e| e.reason.contains("不一致")),
        "串群写入没被拦住",
    );
    // 上限：5000 条时是**拒写**，不是环形丢弃。整档预置一次写完，避免真跑 5000 次 sync。
    {
        let cap_dir = target.join("threads_cap");
        let cap_group = Group::new("长群", "/repo/long").expect("建群应成功");
        let seed = GroupMessage::new(
            cap_group.thread_id().clone(),
            agent("claude"),
            None,
            "种子行",
        )
        .expect("种子消息应合法");
        let cap_path = append_message(&cap_dir, &cap_group, &seed).expect("首条应能追加");
        let one_line = std::fs::read_to_string(&cap_path).expect("读种子行应成功");
        std::fs::write(&cap_path, one_line.repeat(THREAD_MESSAGE_CAP)).expect("预置上限行数应成功");
        let over = append_message(
            &cap_dir,
            &cap_group,
            &GroupMessage::new(
                cap_group.thread_id().clone(),
                agent("claude"),
                None,
                "第 5001 条",
            )
            .expect("消息应合法"),
        );
        let kept = std::fs::read_to_string(&cap_path)
            .map(|t| t.lines().count())
            .unwrap_or(0);
        r.check(
            "达到 THREAD_MESSAGE_CAP 时拒写并说明原因，历史一条不丢（不做环形截断）",
            over.as_ref()
                .err()
                .is_some_and(|e| e.reason.contains("上限"))
                && kept == THREAD_MESSAGE_CAP
                && load_thread(&cap_dir, &cap_group).messages.len() == THREAD_MESSAGE_CAP,
            format!("{over:?} 行数={kept}"),
        );
    }
    // 左栏「群里有 N 条」这类展示走 list_threads，档名解析口径单点。
    {
        let second = Group::new("第二个群", "/repo/two").expect("建群应成功");
        append_message(
            &target.join("threads_list"),
            &second,
            &GroupMessage::new(second.thread_id().clone(), agent("trae"), None, "在")
                .expect("消息应合法"),
        )
        .expect("第二个群应能追加");
        let listed = list_threads(
            &target.join("threads_list"),
            &[second.clone(), th_group.clone()],
        );
        r.check(
            "list_threads 每群一条结论：有消息的报 1 条，没档的报 0 条且不算错误",
            listed.len() == 2
                && listed
                    .iter()
                    .any(|(id, o)| *id == second.id.to_string() && o.messages.len() == 1)
                && listed.iter().any(|(id, o)| {
                    *id == th_group.id.to_string() && o.messages.is_empty() && o.errors.is_empty()
                }),
            format!(
                "{:?}",
                listed
                    .iter()
                    .map(|(id, o)| (id.clone(), o.summary()))
                    .collect::<Vec<_>>()
            ),
        );
    }

    // --- 23. 角色主键口径与「角色 ≠ agent 的从属记录」 --------------------------
    // 座位不变量删掉后补回来的等价强度（R-3）：角色可独立于 agent 存在、可被任意多个
    // agent 引用、改名换名不换主键、存量截断 id 兼容读。
    let key_dir = target.join("roles_key");
    let keyed = Role::create(NewRole {
        name: "口径角色".into(),
        description: "主键稳定性用".into(),
        persona: "你是用来钉主键口径的角色。".into(),
        model: None,
        color: RoleColor::Green,
        magpie_route: None,
        builtin: true,
    })
    .expect("建角色应成功");
    r.check(
        "新建角色拿满长主键（uuid simple，32 字），不是被腰斩的 8 字",
        keyed.id.as_str().chars().count() == 32,
        format!("实际 id {:?}", keyed.id.as_str()),
    );
    std::fs::create_dir_all(&key_dir).expect("建角色目录应成功");
    std::fs::write(
        key_dir.join(role_filename("口径角色", keyed.id.as_str())),
        render_role_file(&keyed).expect("渲染应成功"),
    )
    .expect("预置角色档应成功");
    let keyed_back = load_roles_dir(&key_dir);
    r.check(
        "frontmatter 写全量 id（旧版在这里截 8 字：读侧原样采纳 → 一次编辑即断链）",
        std::fs::read_to_string(key_dir.join(role_filename("口径角色", keyed.id.as_str())))
            .is_ok_and(|t| t.contains(&format!("id: {}", keyed.id))),
        "档里没写全量 id",
    );
    r.check(
        "id 往返保真：写→读主键不变，且降级计数为 0",
        keyed_back.roles.len() == 1
            && keyed_back.roles[0].id == keyed.id
            && keyed_back.id_absent == 0
            && keyed_back.id_truncated == 0,
        keyed_back.summary(),
    );
    // 改名只动名字：id 不变，且**同 id 的两条档会被拒**——改名后必须由写侧替换旧档，
    // 不能两条并存（并存等于同一主键有两个真相源）。
    let mut renamed_role = keyed.clone();
    renamed_role.rename("换名角色").expect("角色改名应成功");
    let renamed_written = write_role_file(&key_dir, &renamed_role);
    r.check(
        "改名不换主键（rename 只动 name，id 原样保留）",
        renamed_role.id == keyed.id && renamed_written.is_ok(),
        format!("{renamed_written:?}"),
    );
    let after_rename = load_roles_dir(&key_dir);
    r.check(
        "同 id 两条档：第二条被拒且原因指名删谁（主键唯一性由载体兜住）",
        after_rename.roles.len() == 1
            && after_rename.roles[0].id == keyed.id
            && after_rename
                .errors
                .iter()
                .any(|e| e.reason.contains("同一个角色不能有两条档")),
        format!(
            "{} / {:?}",
            after_rename.summary(),
            after_rename.errors.len()
        ),
    );
    // 存量兼容：旧版截断档照原样采纳（那是它们唯一可寻址的身份），但必须**被数出来**。
    let legacy_dir = target.join("roles_legacy");
    std::fs::create_dir_all(&legacy_dir).expect("建存量目录应成功");
    let legacy_hex = "a1b2c3d4";
    std::fs::write(
        legacy_dir.join(format!("老角色--{legacy_hex}.md")),
        format!(
            "---\nid: {legacy_hex}\nname: 老角色\ndescription: 存量档\ncolor: Blue\n---\n存量人设正文。\n"
        ),
    )
    .expect("写存量档应成功");
    std::fs::write(
        legacy_dir.join("没主键--role.md"),
        "---\nname: 没主键\ndescription: 老老档\ncolor: Red\n---\n正文。\n",
    )
    .expect("写无 id 档应成功");
    let legacy = load_roles_dir(&legacy_dir);
    r.check(
        "存量 8 字截断 id 兼容读：原样采纳、不擅自换 uuid（换了旧 bindings 就指错东西）",
        is_legacy_truncated_id(legacy_hex)
            && legacy
                .roles
                .iter()
                .any(|role| role.id.as_str() == legacy_hex)
            && legacy.id_truncated == 1,
        format!(
            "{} / ids={:?}",
            legacy.summary(),
            legacy
                .roles
                .iter()
                .map(|role| role.id.as_str())
                .collect::<Vec<_>>()
        ),
    );
    r.check(
        "没写 id 键的老档：现生成主键 + 计数报出来（summary 里必须能看到这条降级）",
        legacy.id_absent == 1
            && legacy.roles.len() == 2
            && legacy.summary().contains("没有 id 键")
            && legacy.roles.iter().all(|role| {
                role.id.as_str().chars().count() == ID_SHORT
                    || role.id.as_str().chars().count() == 32
            }),
        legacy.summary(),
    );
    r.check(
        "文件名 id8 段只是显示：档名的 id 段与 frontmatter 全量 id 前 8 字一致，不参与身份",
        role_filename("口径角色", keyed.id.as_str()).starts_with(&format!(
            "口径角色--{}",
            keyed.id.as_str().chars().take(ID_SHORT).collect::<String>()
        )),
        role_filename("口径角色", keyed.id.as_str()),
    );
    // 角色是独立表，不是 agent 的从属记录（对齐 panel-bk `roles.json` 独立表 +
    // 主键 `sha256(name:at)` 与 agent 无关）：三个 agent 引用同一个角色，
    // 角色表仍只有一行；身份差异落在 `(agent, role)` 上。
    {
        let mut table = RolesFile::default();
        table.roles.insert(keyed.id.clone(), keyed.clone());
        let bound: Vec<(AgentId, RoleId)> = ["claude", "qoder", "trae"]
            .iter()
            .map(|name| (agent(name), keyed.id.clone()))
            .collect();
        let round = serde_json::from_str::<RolesFile>(&serde_json::to_string(&table).unwrap());
        r.check(
            "同一角色被三个 agent 引用仍只占角色表一行（角色独立于 agent，可复用）",
            bound.len() == 3
                && round.as_ref().is_ok_and(|t| t.roles.len() == 1)
                && bound
                    .iter()
                    .map(|(_, role)| role)
                    .collect::<Vec<_>>()
                    .windows(2)
                    .all(|w| w[0] == w[1]),
            format!("{bound:?} → {:?}", round.as_ref().map(|t| t.roles.len())),
        );
        r.check(
            "落色是 (agent, role) 的纯函数：同一对身份两次落色相等（角色不靠落色携带身份）",
            color_for_identity("agent-claude", Some(keyed.id.as_str()))
                == color_for_identity("agent-claude", Some(keyed.id.as_str())),
            "同一 (agent, role) 的颜色不稳定，说明落色不是纯函数",
        );
        r.check(
            "不带角色的身份与带角色的身份是两条键（删角色不该抹掉历史的前提）",
            identity_key("agent-claude", None)
                != identity_key("agent-claude", Some(keyed.id.as_str())),
            "无角色与有角色算同一个身份",
        );
    }
    // 自定义 agent（不在任何名册里的 id）能否入群：**能**，契约层不做身份白名单。
    // 这条替代原先的座位不变量，钉的是「谁能成为成员」的口径边界。
    {
        let mut g = Group::new("自定义群", "/repo/custom").expect("建群应成功");
        let custom = AgentId::build("我自己起的名字");
        let added = custom
            .as_ref()
            .map(|id| g.add_member(id.clone()))
            .expect("自定义 id 应能通过身份构造");
        r.check(
            "自定义 agent id（不在任何名册里）可以入群：契约不做身份白名单，名册属会话层",
            added.as_ref().is_ok_and(|m| *m == Membership::Added)
                && g.has_member(custom.as_ref().expect("id 应在")),
            format!("{added:?}"),
        );
        r.check(
            "但空白 id 仍然不行：`AgentId` 自己就拒，不留到入群时才炸",
            AgentId::build("   ").is_err() && AgentId::build("").is_err(),
            "空白 agent id 竟然构造成功了",
        );
        r.check(
            "成员上限 = MEMBER_LIMIT 且第 11 个被拒时前 10 个不动（不写一半）",
            {
                let mut big = Group::new("满群", "/repo/big").expect("建群应成功");
                let mut n = 0;
                for i in 0..panel_agent_group::contract::MEMBER_LIMIT {
                    if big
                        .add_member(agent(&format!("m{i}")))
                        .is_ok_and(|m| m == Membership::Added)
                    {
                        n += 1;
                    }
                }
                let overflow = big.add_member(agent("溢出"));
                n == panel_agent_group::contract::MEMBER_LIMIT
                    && big.members.len() == n
                    && matches!(overflow, Err(ContractError::MembersFull { .. }))
            },
            "成员上限或溢出拒绝行为不对",
        );
    }

    // --- 24. 存量重复档：读路径收拢 + 逐条点名（ defect 1/2/4 的实盘形状） --------
    // 这一段刻意不用"干净夹具"：全部照 `~/.panel-oss/agent_group` 里**真实存在过**的
    // 档形来造（裸名旧档 + `<slug>--<id8>.md` 新档并存、两个群主键前 8 字相同、
    // 两个群登记同一个目录）。真实数据的形状才是闸口该钉的东西，
    // 自造理想夹具只会测出「代码对自己很合适」。
    {
        let dup_dir = target.join("dup_carrier/groups");
        std::fs::create_dir_all(&dup_dir).expect("建重复档夹具应成功");
        let home = target.join("dup_carrier/home");
        std::fs::create_dir_all(&home).expect("建群目录应成功");
        let home_s = home.display().to_string();
        // 实盘主键：两条群 id 只差最后一字，**前 8 字完全相同**（`a1b2c3d4`）。
        let id_a = "a1b2c3d4e5f6470890abcdef12345601";
        let id_b = "a1b2c3d4e5f6470890abcdef12345602";
        let body = |id: &str, name: &str| {
            format!("---\nid: {id}\nname: {name}\ncwd: {home_s}\nmembers: claude, qoder\n---\n")
        };
        // 每个群两条档：裸名旧档（上一代写路径留下的）+ 新口径档。
        std::fs::write(dup_dir.join("前端小组.md"), body(id_a, "前端小组")).expect("写旧档应成功");
        std::fs::write(
            dup_dir.join(group_filename("前端小组", id_a)),
            body(id_a, "前端小组"),
        )
        .expect("写新档应成功");
        std::fs::write(dup_dir.join("单人组.md"), body(id_b, "单人组")).expect("写旧档应成功");
        std::fs::write(
            dup_dir.join(group_filename("单人组", id_b)),
            body(id_b, "单人组"),
        )
        .expect("写新档应成功");

        let loaded = load_groups_dir(&dup_dir);
        r.check(
            "四份档收拢成两个群（旧裸名档不再算第三个真相）",
            loaded.groups.len() == 2 && loaded.duplicates == 2 && loaded.errors.len() == 2,
            loaded.summary(),
        );
        r.check(
            "收拢保留的是新口径那条（档名可被写路径原样重算）",
            loaded.groups.iter().all(|g| {
                std::fs::metadata(dup_dir.join(group_filename(&g.display_name, g.id.as_str())))
                    .is_ok()
            }),
            loaded.summary(),
        );
        r.check(
            "每条重复都点名要删谁（含对方档名，不许只报个数）",
            loaded
                .errors
                .iter()
                .all(|e| e.reason.contains(".md") && e.reason.contains("请删除"))
                && loaded
                    .errors
                    .iter()
                    .map(|e| e.path.display().to_string())
                    .collect::<Vec<_>>()
                    .iter()
                    .all(|p| p.ends_with("前端小组.md") || p.ends_with("单人组.md")),
            format!(
                "{:?}",
                loaded.errors.iter().map(|e| &e.reason).collect::<Vec<_>>()
            ),
        );
        r.check(
            "同主键的重复不算「两个群被登记成一个」（distinct 计数为 0）",
            loaded.distinct_ids_conflict == 0,
            loaded.summary(),
        );
        // 一群一目录：两群同目录 + 成员重叠 → `group_for` 必然判 Ambiguous，
        // 这件事必须在**加载结果**里点名（不靠调用方自己重扫一遍）。
        r.check(
            "两群同目录且共用成员 → 加载结果里点出这一对（含两个群名与目录）",
            loaded.conflicts.len() == 1
                && loaded.conflicts[0].shared_members
                    == vec!["claude".to_owned(), "qoder".to_owned()]
                && loaded.conflicts[0].reason.contains("前端小组")
                && loaded.conflicts[0].reason.contains("单人组")
                && loaded.conflicts[0].cwd == canonical_cwd(&home_s),
            format!(
                "{:?}",
                loaded
                    .conflicts
                    .iter()
                    .map(|c| &c.reason)
                    .collect::<Vec<_>>()
            ),
        );
        r.check(
            "冲突不丢档：两个群都还在名单里",
            loaded.groups.len() == 2 && loaded.groups.iter().all(|g| g.members.len() == 2),
            loaded.summary(),
        );
        r.check(
            "summary 把冲突报出来（界面只读这一句也不能漏）",
            loaded.summary().contains("共用同一个归一后目录"),
            loaded.summary(),
        );

        // 同名同目录但**主键不同**：这是两个群被登记成同一个，收拢必须另外计数。
        let key_dir = target.join("dup_key/groups");
        std::fs::create_dir_all(&key_dir).expect("建主键冲突夹具应成功");
        std::fs::write(
            key_dir.join("重名群--deadbeef.md"),
            format!("---\nid: deadbeef0000470890abcdef12345601\nname: 重名群\ncwd: {home_s}\nmembers: claude\n---\n"),
        )
        .expect("写档应成功");
        std::fs::write(
            key_dir.join("重名群--cafebabe.md"),
            format!("---\nid: cafebabe0000470890abcdef12345602\nname: 重名群\ncwd: {home_s}\nmembers: qoder\n---\n"),
        )
        .expect("写档应成功");
        let keyed = load_groups_dir(&key_dir);
        r.check(
            "同名同目录不同主键：收拢成一条，但另计为「两个群登记成一个」",
            keyed.groups.len() == 1
                && keyed.duplicates == 1
                && keyed.distinct_ids_conflict == 1
                && keyed.summary().contains("主键不同"),
            keyed.summary(),
        );
        r.check(
            "这类收拢的原因里写清主键不同（不许伪装成同一条档写重了）",
            keyed
                .errors
                .first()
                .is_some_and(|e| e.reason.contains("主键不同")),
            format!("{:?}", keyed.errors.first().map(|e| &e.reason)),
        );

        // 写侧兜住档名撞车：id 段只取前 8 字，前 8 字相同的两个主键不得共用一条档。
        let clash_dir = target.join("clash_write/groups");
        std::fs::create_dir_all(&clash_dir).expect("建撞名夹具应成功");
        let g_a = parse_group_file(
            &clash_dir.join("x"),
            &format!("---\nid: {id_a}\nname: 同前缀群\ncwd: {home_s}\nmembers: claude\n---\n"),
        )
        .expect("群档应可解析");
        let g_b = parse_group_file(
            &clash_dir.join("y"),
            &format!("---\nid: {id_b}\nname: 同前缀群\ncwd: {home_s}\nmembers: qoder\n---\n"),
        )
        .expect("群档应可解析");
        let first_write = write_group_file(&clash_dir, &g_a);
        let second_write = write_group_file(&clash_dir, &g_b);
        r.check(
            "两条不同主键的群算出同一个档名时，第二次写被拒（不静默盖掉前一个）",
            first_write.is_ok()
                && second_write.is_err()
                && second_write
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.reason.contains(id_a) && e.reason.contains("共用一条档")),
            format!("{second_write:?}"),
        );
        r.check(
            "被拒的这次写盘没改动原档（前 8 字相同的另一个群内容完好）",
            std::fs::read_to_string(clash_dir.join(group_filename("同前缀群", id_a)))
                .is_ok_and(|t| t.contains(id_a) && t.contains("claude")),
            "撞名写盘拒了却仍然动了档".to_owned(),
        );

        // 角色侧同形状：裸名旧档（无 id）+ 新口径档（有 id）→ 留可寻址那条。
        let role_dir = target.join("dup_carrier/roles");
        std::fs::create_dir_all(&role_dir).expect("建角色夹具应成功");
        let role_uuid = "f714a02a316049b5a8c60c1b96f0ced2";
        std::fs::write(
            role_dir.join("代码审查.md"),
            "---\nname: 代码审查\ndescription: 裸名旧档\n---\n旧档正文。\n",
        )
        .expect("写角色旧档应成功");
        std::fs::write(
            role_dir.join(role_filename("代码审查", role_uuid)),
            format!(
                "---\nid: {role_uuid}\nname: 代码审查\ndescription: 新口径档\n---\n新档正文。\n"
            ),
        )
        .expect("写角色新档应成功");
        let roles = load_roles_dir(&role_dir);
        r.check(
            "角色同名两条档收拢成一条，且留下带主键的那条（bindings 按名字找角色）",
            roles.roles.len() == 1
                && roles.roles[0].id.as_str() == role_uuid
                && roles.duplicates == 1
                && roles.id_absent == 1,
            format!(
                "{} / {:?}",
                roles.summary(),
                roles
                    .roles
                    .iter()
                    .map(|x| x.id.as_str())
                    .collect::<Vec<_>>()
            ),
        );
        r.check(
            "被拒的角色档也点名删谁（原因指留下那条，path 指向该删的那条）",
            roles.errors.iter().any(|e| {
                e.reason.contains("代码审查--f714a02a.md")
                    && e.reason.contains("同一个角色不能有两条档")
                    && e.path.file_name().is_some_and(|n| n == "代码审查.md")
            }),
            format!(
                "{:?}",
                roles.errors.iter().map(|e| &e.reason).collect::<Vec<_>>()
            ),
        );

        // mtime 决胜：改名留下两条同主键、都是新口径的档时，必须留**后写的那条**，
        // 否则「改完名重启又变回旧名」（按文件名序赌就会赌错）。
        let rn_dir = target.join("rename_residue/roles");
        std::fs::create_dir_all(&rn_dir).expect("建改名残留夹具应成功");
        let mut rn = Role::create(NewRole {
            name: "aaa旧名".to_owned(),
            description: "改名残留".to_owned(),
            persona: "正文甲。".to_owned(),
            model: None,
            color: RoleColor::Blue,
            magpie_route: None,
            builtin: true,
        })
        .expect("建角色应成功");
        write_role_file(&rn_dir, &rn).expect("写旧名档应成功");
        std::thread::sleep(std::time::Duration::from_millis(30));
        rn.rename("zzz新名").expect("角色改名应成功");
        write_role_file(&rn_dir, &rn).expect("写新名档应成功");
        let residue = load_roles_dir(&rn_dir);
        r.check(
            "改名后两条同主键档并存时留下后写的那条（读路径不否决已成功的写盘）",
            residue.roles.len() == 1
                && residue.roles[0].name == "zzz新名"
                // 旧名档在文件名序上更靠前，靠序留者必然选错——这条断言就是钉这个。
                && "aaa旧名" < "zzz新名",
            format!(
                "{:?} / 序：aaa 在前",
                residue
                    .roles
                    .iter()
                    .map(|x| x.name.clone())
                    .collect::<Vec<_>>()
            ),
        );
        r.check(
            "这条收拢也报出重复计数",
            residue.duplicates == 1,
            residue.summary(),
        );

        // 目录拼写漂移（2026-12-10 实测 `~/.panel-oss/agent_group/groups`：一个群写
        // `/Users/…/Study/Panel`、另一个写 `/Users/…/Study/panel`，同一个目录两种串）。
        // 只比字符串会当成"两个目录"，一群一目录的冲突就此隐身；
        // 这条钉的是载体体检走 `canonical_cwd`，不是 `==`。
        let drift_dir = target.join("cwd_drift/groups");
        std::fs::create_dir_all(&drift_dir).expect("建目录漂移夹具应成功");
        let real_dir = target.join("cwd_drift/proj");
        std::fs::create_dir_all(&real_dir).expect("建真实目录应成功");
        let plain = real_dir.display().to_string();
        let slashed = format!("{plain}/");
        std::fs::write(
            drift_dir.join("甲群--11111111.md"),
            format!(
                "---\nid: 111111110000470890abcdef12345601\nname: 甲群\ncwd: {plain}\nmembers: claude\n---\n"
            ),
        )
        .expect("写甲群档应成功");
        std::fs::write(
            drift_dir.join("乙群--22222222.md"),
            format!(
                "---\nid: 222222220000470890abcdef12345602\nname: 乙群\ncwd: {slashed}\nmembers: claude\n---\n"
            ),
        )
        .expect("写乙群档应成功");
        let drifted = load_groups_dir(&drift_dir);
        r.check(
            "两种拼写的同一个目录仍算同目录冲突（不是两个安全目录），且两档都不丢",
            drifted.groups.len() == 2
                && drifted.duplicates == 0
                && drifted.conflicts.len() == 1
                && drifted.conflicts[0].cwd == canonical_cwd(&plain)
                && drifted.conflicts[0].shared_members == ["claude".to_owned()],
            format!(
                "{} / 归一到 {:?}",
                drifted.summary(),
                drifted
                    .conflicts
                    .iter()
                    .map(|c| c.cwd.clone())
                    .collect::<Vec<_>>()
            ),
        );

        // 没有 `id:` 的存量档（实盘 7 个角色档全是这种）：主键是每次加载现编的，
        // 所以**跨次加载不稳定**。读侧仍算可寻址（不计缺陷），但这条断言把
        // "回填之前，任何按主键的引用都不成立、只有名字成立"这件事钉在闸口上。
        let unstable_dir = target.join("id_absent/roles");
        std::fs::create_dir_all(&unstable_dir).expect("建无主键夹具应成功");
        std::fs::write(
            unstable_dir.join("bug-analyzer.md"),
            "---\nname: bug-analyzer\ndescription: 无 id 旧档\n---\n正文。\n",
        )
        .expect("写无主键档应成功");
        let first_load = load_roles_dir(&unstable_dir);
        let second_load = load_roles_dir(&unstable_dir);
        r.check(
            "无主键档两次加载：名字稳、主键不稳（所以按主键的引用不能落在回填前的档上）",
            first_load.roles.len() == 1
                && second_load.roles.len() == 1
                && first_load.roles[0].name == second_load.roles[0].name
                && first_load.roles[0].id.as_str() != second_load.roles[0].id.as_str()
                && first_load.id_absent == 1,
            format!(
                "{:?} vs {:?}",
                (
                    &first_load.roles[0].name,
                    first_load.roles[0].id.as_str().to_owned()
                ),
                (
                    &second_load.roles[0].name,
                    second_load.roles[0].id.as_str().to_owned()
                )
            ),
        );
        write_role_file(&unstable_dir, &first_load.roles[0]).expect("回填无主键档应成功");
        let backfilled = load_roles_dir(&unstable_dir);
        r.check(
            "回填后主键落进档里（留下的是新口径那条），旧裸名档当场变成一条待删重复",
            backfilled.roles.len() == 1
                && backfilled.roles[0].id.as_str() == first_load.roles[0].id.as_str()
                && backfilled.duplicates == 1
                // id_absent 是**按档**计数的体检值：旧裸名档物理上还在目录里，就还该被数到
                // （修的是"哪几个档没有身份"，不是"留下了几个"）。它归零的时点是下面删除之后。
                && backfilled.id_absent == 1,
            format!(
                "{} / 回填前 {:?} → 回填后 {:?} / 档 {:?}",
                backfilled.summary(),
                first_load.roles[0].id.as_str(),
                backfilled
                    .roles
                    .iter()
                    .map(|x| x.id.as_str().to_owned())
                    .collect::<Vec<_>>(),
                std::fs::read_dir(&unstable_dir)
                    .map(|it| it
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().to_string())
                        .collect::<Vec<_>>())
                    .unwrap_or_default()
            ),
        );
        // 按 `--repair` 的口径把被顶掉的旧档删掉，再看稳定性：这一步是"回填收敛"的终点。
        std::fs::remove_file(unstable_dir.join("bug-analyzer.md")).expect("删被顶掉的旧档应成功");
        let repaired_a = load_roles_dir(&unstable_dir);
        let repaired_b = load_roles_dir(&unstable_dir);
        r.check(
            "收拢后只剩一条档：主键跨次加载恒定、无身份档归零，重复计数归零（repair 的收敛判据）",
            repaired_a.roles.len() == 1
                && repaired_a.duplicates == 0
                && repaired_a.id_absent == 0
                && repaired_a.errors.is_empty()
                && repaired_a.roles[0].id.as_str() == repaired_b.roles[0].id.as_str()
                && std::fs::read_dir(&unstable_dir)
                    .map(|it| it.count())
                    .unwrap_or(0)
                    == 1,
            repaired_a.summary(),
        );
    }

    // --- 25. `--repair` 自己也得有执行证据（只说过"能回填"，没测过它到底动了几次盘） --
    // 直接调 `--repair` 用的那同一个函数（不另起子进程：本 crate 的 lint 禁
    // `std::process::Command`，而且起子进程测的是"进程装配"，这里要测的是判删逻辑本身）。
    // 缺省 dry-run 不许动盘，`--apply` 才动，且只代删
    // **同主键 + 按当前口径渲染字节完全一致**的纯副本；主键不同或内容有差的一律留给人。
    // 删档是不可撤销的数据动作，所以这条必须钉在闸口里，不能只靠人跑一遍看看。
    {
        let rp = target.join("repair_prune");
        let rg = rp.join("groups");
        let rr = rp.join("roles");
        let proj = rp.join("proj");
        for d in [&rg, &rr, &proj] {
            std::fs::create_dir_all(d).expect("建 repair 夹具应成功");
        }
        let home_s = proj.display().to_string();

        // 群：一条纯副本（该删）+ 一条同主键但成员不同（不该删）。
        let g_dup = parse_group_file(
            &rg.join("x"),
            &format!(
                "---\nid: 515151510000470890abcdef12345601\nname: 副本群\ncwd: {home_s}\nmembers: claude, qoder\n---\n"
            ),
        )
        .expect("副本群档应可解析");
        let g_dup_path = write_group_file(&rg, &g_dup).expect("写群档应成功");
        std::fs::copy(&g_dup_path, rg.join("副本群.md")).expect("复制纯副本应成功");
        let g_real = parse_group_file(
            &rg.join("y"),
            &format!(
                "---\nid: 525252520000470890abcdef12345602\nname: 改过群\ncwd: {home_s}\nmembers: claude, qoder\n---\n"
            ),
        )
        .expect("改过群档应可解析");
        write_group_file(&rg, &g_real).expect("写改过群档应成功");
        std::fs::write(
            rg.join("改过群.md"),
            format!(
                "---\nid: 525252520000470890abcdef12345602\nname: 改过群\ncwd: {home_s}\nmembers: claude\n---\n"
            ),
        )
        .expect("写同主键不同成员的旧档应成功");

        // 角色：同样一纯一改。
        let r_dup = parse_role_file(
            &rr.join("x"),
            "---\nid: 616161610000470890abcdef12345601\nname: 副本角色\ndescription: 存量\
             \n---\n同一份正文。\n",
        )
        .expect("副本角色档应可解析");
        let r_dup_path = write_role_file(&rr, &r_dup).expect("写角色档应成功");
        std::fs::copy(&r_dup_path, rr.join("副本角色.md")).expect("复制角色纯副本应成功");
        let r_real = parse_role_file(
            &rr.join("y"),
            "---\nid: 626262620000470890abcdef12345602\nname: 改过角色\ndescription: 存量\
             \n---\n新正文。\n",
        )
        .expect("改过角色档应可解析");
        write_role_file(&rr, &r_real).expect("写改过角色档应成功");
        std::fs::write(
            rr.join("改过角色.md"),
            "---\nid: 626262620000470890abcdef12345602\nname: 改过角色\ndescription: 存量\
             \n---\n旧正文，有人只改了旧档。\n",
        )
        .expect("写同主键不同正文的旧档应成功");

        let count = |dir: &Path| -> usize {
            std::fs::read_dir(dir)
                .map(|it| it.flatten().count())
                .unwrap_or(0)
        };
        let join = |v: &[String]| v.join(" ┃ ");

        let dry = prune_identical_duplicates(&rg, &rr, false);
        r.check(
            "dry-run 判得清该删谁、该留谁，但一个文件也不动（dry 是真 dry）",
            dry.pruned_groups == 1
                && dry.pruned_roles == 1
                && dry.held_groups == 1
                && dry.held_roles == 1
                // 夹具每边 4 条：两个群/角色各一条正档 + 一条旧名档，dry-run 后一条不少。
                && count(&rg) == 4
                && count(&rr) == 4,
            join(&dry.notes),
        );
        r.check(
            "两类决定各自点名到档名（将删的是纯副本，不代删的是有人单独改过的那条）",
            dry.notes
                .iter()
                .any(|n| n.starts_with("将删除 群档 副本群.md"))
                && dry
                    .notes
                    .iter()
                    .any(|n| n.starts_with("将删除 角色档 副本角色.md"))
                && dry
                    .notes
                    .iter()
                    .any(|n| n.starts_with("不代删 群档 改过群.md"))
                && dry
                    .notes
                    .iter()
                    .any(|n| n.starts_with("不代删 角色档 改过角色.md")),
            join(&dry.notes),
        );

        let applied = prune_identical_duplicates(&rg, &rr, true);
        let after: Vec<String> = {
            let mut v = Vec::new();
            for d in [&rg, &rr] {
                for e in std::fs::read_dir(d).expect("读夹具目录应成功").flatten() {
                    v.push(e.file_name().to_string_lossy().to_string());
                }
            }
            v.sort();
            v
        };
        r.check(
            "纯副本被删掉，有信息差的那条留下（不替用户取舍）",
            applied
                .notes
                .iter()
                .all(|n| !n.starts_with("将删除") && !n.contains("失败"))
                && after
                    == [
                        "副本群--51515151.md",
                        "副本角色--61616161.md",
                        "改过群--52525252.md",
                        "改过群.md",
                        "改过角色--62626262.md",
                        "改过角色.md",
                    ]
                    .iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>(),
            format!("{} ┃ 剩 {after:?}", join(&applied.notes)),
        );

        let again = prune_identical_duplicates(&rg, &rr, true);
        r.check(
            "再跑一次不再删任何东西（repair 收敛，不是每次启动都动盘）",
            again.pruned_groups == 0
                && again.pruned_roles == 0
                // 每边剩 3 条：正档 + 那条"有人只改了旧档"的（该留），纯副本已不在。
                && count(&rg) == 3
                && count(&rr) == 3,
            join(&again.notes),
        );

        // 收拢结果仍能读出两个群、且那条"只改了旧档"的信息没被抹掉：它留在盘上等人取舍。
        let pruned = load_groups_dir(&rg);
        r.check(
            "删完纯副本后读路径只剩两条真群，剩下的重复仍按逐条原因点名（含档名）",
            pruned.groups.len() == 2
                && pruned.duplicates == 1
                && pruned
                    .errors
                    .first()
                    .is_some_and(|e| e.path.file_name().is_some_and(|n| n == "改过群.md")),
            format!(
                "{} / {:?}",
                pruned.summary(),
                pruned
                    .errors
                    .iter()
                    .map(|e| e
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string())
                    .collect::<Vec<_>>()
            ),
        );
    }

    // --- 23b. 回填写侧的两处守恒（旧版都漏了，且都是"读到了但没留下"）------------
    {
        let rt_dir = target.join("roles_roundtrip/roles");
        std::fs::create_dir_all(&rt_dir).expect("建回填夹具应成功");
        // 存量档形状：8 字截断主键 + 路由键。`magpie_route` 此前**读侧解析、写侧不落**，
        // 于是用户编辑一次（或体检回填一次）路由键就没了，而下次加载看不出它存在过。
        let legacy_raw = "---\nid: a1b2c3d4\nname: 截断路由角色\ndescription: 存量\
                          \nmagpie_route: cwork-deep\n---\n存量正文。\n";
        let mut routed = parse_role_file(&rt_dir.join("x.md"), legacy_raw)
            .expect("存量角色档应可解析（8 字 id 照原样采纳）");
        r.check(
            "读侧确实拿到了路由键（否则写侧漏落这件事无从谈起）",
            routed.magpie_route.as_deref() == Some("cwork-deep"),
            format!("{:?}", routed.magpie_route),
        );
        let wrote = write_role_file(&rt_dir, &routed);
        let on_disk = wrote
            .as_ref()
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        r.check(
            "回填写盘保留主键原值（8 字截断 id 不被换成新 uuid，也不再截短）",
            wrote.is_ok() && on_disk.contains("id: a1b2c3d4\n"),
            format!("{wrote:?} / {on_disk:?}"),
        );
        r.check(
            "回填写盘把 magpie_route 落回去（往返守恒，不是只读不写）",
            on_disk.contains("magpie_route: cwork-deep"),
            on_disk,
        );
        let back = load_roles_dir(&rt_dir);
        r.check(
            "写后再读：主键、路由键、旧版截断计数三项都不变（编辑保存不再是破坏性动作）",
            back.roles.len() == 1
                && back.roles[0].id.as_str() == "a1b2c3d4"
                && back.roles[0].magpie_route.as_deref() == Some("cwork-deep")
                && back.id_truncated == 1
                && back.id_absent == 0,
            format!(
                "{} / {:?}",
                back.summary(),
                back.roles.first().map(|r| r.id.as_str())
            ),
        );
        // 同一条档再写一次：档名与内容都不该变（回填必须是幂等的，否则体检每跑一次
        // 就多留一份档，把"一个角色一条档"重新变成多个真相）。
        let again = write_role_file(&rt_dir, &back.roles[0]);
        let files_now: Vec<String> = std::fs::read_dir(&rt_dir)
            .expect("目录应可读")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        r.check(
            "重复回填幂等：不产生第二条档，档名仍是 <slug>--<id8>.md",
            again.is_ok()
                && files_now.len() == 1
                && files_now[0] == role_filename("截断路由角色", "a1b2c3d4"),
            format!("{files_now:?}"),
        );
        routed.rename("改名后角色").expect("改名应成功");
        let renamed = write_role_file(&rt_dir, &routed);
        r.check(
            "改名回填换新档名，主键与路由键不动",
            renamed.is_ok()
                && renamed.as_ref().is_ok_and(|p| {
                    p.file_name()
                        .is_some_and(|n| n == role_filename("改名后角色", "a1b2c3d4").as_str())
                }),
            format!("{renamed:?}"),
        );
    }

    // --- 汇总 ---------------------------------------------------------------
    println!();
    println!("通过 {} 项，失败 {} 项", r.pass, r.fail);
    println!(
        "本工具未覆盖（须在后续单元实测）：视觉验收、真实会话端到端、跨进程锁、并发写；图片头像单元已按 panel 上游结论砍掉，不再校验。"
    );
    // caps 接不住、必须人来裁定的三件事，每次运行都打在结论后面（R-3：未收口的东西
    // 不该只躺在源码注释里）。每条按行拆开，避免 rustfmt 把续行折成一整条长串。
    println!("接不住 1/3 谁是真相：storage.rs 的 JSON 单档与 *_file.rs 的 md 载体并存，");
    println!(
        "  两边 id 口径不同（JSON 收调用方给的 seq id、md 用 uuid），收口前 caps 只能各自自证。"
    );
    println!("接不住 2/3 群消息线程的读者只有侧栏（app 侧 `messages_file::load_thread` 渲染 + ");
    println!(
        "  `agent_group::append_group_message` 发言写盘）；agent 运行时不读 threads——群里发言不驱动任何 bot，"
    );
    println!("  派工仍是 tasks 单通道，这条接缝没接（本工具只能证明载体读写两侧自洽）。");
    println!(
        "接不住 3/3 群 cwd 归一只发生在 UI 建群路径（`left_panel.rs` realpath 后写入）：本工具的写侧仍原样落串，"
    );
    println!("  非 UI 入口（--repair / 直接调 API / 旧档迁移）照样能把未归一路径写上盘。");
    if r.fail > 0 {
        std::process::exit(1);
    }
}

/// 回填存量载体目录到当前口径（`--repair`，缺省 dry-run，`--apply` 才动盘）。
///
/// 只做四件事，且前每件都要求「这条档我们刚完整读通」：
/// 1. 按 `*_filename` 现算的名字重写角色/群档（补上缺失的 `id:`、换掉旧裸名档名）；
/// 2. 新档写成功后，删除被它取代的旧档——**只在旧档没有自己的身份时**：
///    角色档要求 frontmatter 无 `id:`（那条身份是本工具刚生成的，旧档没有可被抹掉的主键），
///    群档要求旧档主键与本次相同（不同主键的是两个群，删谁都是替用户做取舍）；
/// 3. 解析失败的档一律不碰（宁可留着坏档让人看，不许用"修"的名义把它盖掉）；
/// 4. 读路径判为重复而拒用的档（`errors` 里那些「请删除本档」），只代删
///    **同主键且按当前口径渲染字节完全一致**的纯副本——判据是字节一致，不是"看着差不多"，
///    所以删除是无信息差的；主键不同或内容有差的仍是用户改过的那条，只点名不代删。
///
/// 幂等：回填后的档名已等于现算口径，副本删过一次就不存在，第二次跑无事可做。
fn repair_existing(root: &Path, apply: bool) {
    let pick = |sub: &str| {
        let nested = root.join(sub);
        if nested.is_dir() {
            nested
        } else {
            root.to_path_buf()
        }
    };
    println!(
        "== repair（{}）：{} ==",
        if apply {
            "已落盘"
        } else {
            "dry-run，未写盘"
        },
        root.display()
    );

    let report = |moved: &mut usize, note: String| {
        *moved += 1;
        println!("  {note}");
    };

    // --- 角色 ---
    let roles_dir = pick("roles");
    let roles = load_roles_dir(&roles_dir);
    println!("[roles] {}（{}）", roles_dir.display(), roles.summary());
    if roles.id_absent > 0 {
        // 无 `id:` 的档每次加载都现编主键，跨进程的 dry-run 与 apply 必然给出不同档名。
        // 不写这句，用户会去核对一个永远不会出现的文件名（R-3）。
        println!(
            "  ⚠ 其中 {} 个档没有 id 键，主键是本次加载现编的：dry-run 预览的档名 ≠ --apply 落盘档名（每次运行重新生成），最终档名以 --apply 后 probe 为准。",
            roles.id_absent
        );
    }
    let mut moved = 0usize;
    let mut held = 0usize;
    for (i, role) in roles.roles.iter().enumerate() {
        let want = role_filename(&role.name, role.id.as_str());
        let got = roles.files.get(i).cloned().unwrap_or_default();
        if got == want {
            continue;
        }
        if !apply {
            report(&mut moved, format!("将回填 角色 {got} → {want}"));
            continue;
        }
        match write_role_file(&roles_dir, role) {
            Ok(path) => {
                let old = roles_dir.join(&got);
                let supersede = std::fs::read_to_string(&old)
                    .ok()
                    // 旧档自己没写主键 → 它没有可被抹掉的身份，新档是它的严格超集。
                    .is_some_and(|t| {
                        raw_frontmatter_id(&t).is_none_or(|v| v.trim().is_empty())
                            || parse_role_file(&old, &t).is_ok_and(|x| x.id == role.id)
                    });
                if old != path && supersede {
                    match std::fs::remove_file(&old) {
                        Ok(_) => report(
                            &mut moved,
                            format!("已回填 角色 {got} → {want}，旧档已删除"),
                        ),
                        Err(e) => report(
                            &mut moved,
                            format!(
                                "已回填 角色 {got} → {want}，旧档删除失败：{e}（读路径已按口径留新档）"
                            ),
                        ),
                    }
                } else {
                    held += 1;
                    report(
                        &mut moved,
                        format!(
                            "已回填 角色 → {want}，但保留 {got}（它另有主键，两个角色不替用户删）"
                        ),
                    );
                }
            }
            Err(e) => {
                held += 1;
                println!("  拒绝回填 角色 {got}：{}", e.reason);
            }
        }
    }
    if moved == 0 && apply {
        println!("  角色侧无需回填（档名与主键都已是当前口径）");
    }
    if held > 0 {
        println!("  角色侧有 {held} 条被刻意保留，需人来取舍");
    }

    // --- 群 ---
    let groups_dir = pick("groups");
    let groups = load_groups_dir(&groups_dir);
    println!("[groups] {}（{}）", groups_dir.display(), groups.summary());
    let mut gmoved = 0usize;
    let mut gheld = 0usize;
    for (i, group) in groups.groups.iter().enumerate() {
        let want = group_filename(&group.display_name, group.id.as_str());
        let got = groups.files.get(i).cloned().unwrap_or_default();
        if got == want {
            continue;
        }
        if !apply {
            println!("  将回填 群 {got} → {want}");
            gmoved += 1;
            continue;
        }
        match write_group_file(&groups_dir, group) {
            Ok(path) => {
                let old = groups_dir.join(&got);
                let same_key = std::fs::read_to_string(&old)
                    .ok()
                    .is_some_and(|t| parse_group_file(&old, &t).is_ok_and(|x| x.id == group.id));
                if old != path && same_key {
                    match std::fs::remove_file(&old) {
                        Ok(_) => {
                            println!("  已回填 群 {got} → {want}，旧档已删除");
                        }
                        Err(e) => {
                            println!("  已回填 群 {got} → {want}，旧档删除失败：{e}");
                        }
                    }
                    gmoved += 1;
                } else {
                    gheld += 1;
                    println!("  已回填 群 → {want}，但保留 {got}（主键不同 = 两个群，不替用户删）");
                }
            }
            Err(e) => {
                gheld += 1;
                println!("  拒绝回填 群 {got}：{}", e.reason);
            }
        }
    }
    if gmoved == 0 && apply {
        println!("  群侧无需回填");
    }
    if gheld > 0 {
        println!("  群侧有 {gheld} 条被刻意保留，需人来取舍");
    }

    // 同主键纯副本的代删：判据、逐条说明、计数都收在 `prune_identical_duplicates` 里，
    // 那里既是 `--repair` 的动手处，也是闸口（第 25 段）断言的对象——删档不可撤销，
    // 这个判断不能只打印一次就过去。
    let prune = prune_identical_duplicates(&groups_dir, &roles_dir, apply);
    for note in &prune.notes {
        println!("  {note}");
    }
    if prune.residual_groups + prune.residual_roles > 0 {
        println!(
            "待用户取舍：群 {} 条、角色 {} 条被读路径拒用（本工具已按无损判据清掉纯副本 群 {} 条、角色 {} 条；剩下的逐条原因见 --probe）",
            prune.residual_groups, prune.residual_roles, prune.pruned_groups, prune.pruned_roles
        );
    }
    if apply && prune.pruned_groups + prune.pruned_roles > 0 {
        println!("（上面这些删除不可撤销，故只在 --apply 下发生；再跑一次应无删除 = 幂等）");
    }
    println!(
        "（{}；再跑一次应无动作 = 幂等）",
        if apply { "已落盘" } else { "dry-run" }
    );
}

/// `--repair` 的"代删纯副本"这一步的全部判断与计数。
///
/// 判据不是「两条档看起来差不多」，而是「两条档按**当前口径渲染出来的字节**完全一致」：
/// 一致 ⇒ 旧档不含任何新档没有的信息（群名/目录/成员、角色名/人设/模型全同），删掉不丢数据；
/// 不一致 ⇒ 里面真有人改过的那一条，删谁都是替用户做取舍，这里只点名不动手。
/// 主键不同（两个群/两个角色登记成一个）同样不动手——那是两个身份，不是一个副本。
/// 解析失败的档一律不碰（宁可留着坏档让人看，不许借"修"的名义把它盖掉）。
///
/// 返回值既是打印材料，也是闸口第 25 段的断言对象：删档是不可撤销的数据动作，
/// 它的判定必须可被检查，不能只 `println!` 一次就过去了。
struct PruneReport {
    /// 逐条说明（`将删除…` / `已删除…` / `不代删…`），顺序与判定顺序一致。
    notes: Vec<String>,
    /// 判定为纯副本的条数：dry-run 下是"将删"的计划数，`--apply` 下是实删数。
    pruned_roles: usize,
    pruned_groups: usize,
    /// 刻意留下的条数（有信息差 / 主键不同 / 删除失败）。
    held_roles: usize,
    held_groups: usize,
    /// 本轮结束后仍被读路径拒用的档数（= 拒用总数 − 本轮清掉的纯副本数）。
    residual_roles: usize,
    residual_groups: usize,
}

fn prune_identical_duplicates(groups_dir: &Path, roles_dir: &Path, apply: bool) -> PruneReport {
    // 重新读一遍：回填那两轮可能已经改过目录，用旧 `errors` 判删会数错。
    let roles_now = load_roles_dir(roles_dir);
    let groups_now = load_groups_dir(groups_dir);
    let mut notes = Vec::new();
    let mut pruned_roles = 0usize;
    let mut pruned_groups = 0usize;
    let mut held_roles = 0usize;
    let mut held_groups = 0usize;

    for err in &roles_now.errors {
        let Some(name) = err
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
        else {
            continue;
        };
        if !name.ends_with(".md") {
            continue;
        }
        let pure_copy = std::fs::read_to_string(&err.path)
            .ok()
            .and_then(|t| parse_role_file(&err.path, &t).ok())
            .and_then(|loser| {
                let keeper = roles_now.roles.iter().find(|x| x.id == loser.id)?;
                // 字节级判据：两条档按当前口径渲染出来完全一致才算纯副本。
                let identical = match (render_role_file(keeper), render_role_file(&loser)) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                };
                identical.then(|| loser.id.as_str().to_owned())
            });
        match pure_copy {
            Some(id) if apply => match std::fs::remove_file(&err.path) {
                Ok(_) => {
                    pruned_roles += 1;
                    notes.push(format!(
                        "已删除 角色档 {name}（主键 {id} 的纯副本，渲染字节一致）"
                    ));
                }
                Err(e) => {
                    held_roles += 1;
                    notes.push(format!("删除 角色档 {name} 失败：{e}"));
                }
            },
            Some(id) => {
                pruned_roles += 1;
                notes.push(format!(
                    "将删除 角色档 {name}（主键 {id} 的纯副本，渲染字节一致）"
                ));
            }
            // 主键不同（两个角色撞成一个名字）或内容有差：都是真取舍，不代删。
            None => {
                held_roles += 1;
                notes.push(format!(
                    "不代删 角色档 {name}：与留下的那条主键不同或内容不一致（真取舍，见 --probe 逐条原因）"
                ));
            }
        }
    }

    for err in &groups_now.errors {
        let Some(name) = err
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
        else {
            continue;
        };
        if !name.ends_with(".md") {
            continue;
        }
        let pure_copy = std::fs::read_to_string(&err.path)
            .ok()
            .and_then(|t| parse_group_file(&err.path, &t).ok())
            .and_then(|loser| {
                let keeper = groups_now.groups.iter().find(|g| g.id == loser.id)?;
                // 同上：只有渲染字节一致的重复档才代删。
                let identical = match (render_group_file(keeper), render_group_file(&loser)) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                };
                identical.then(|| loser.id.as_str().to_owned())
            });
        match pure_copy {
            Some(id) if apply => match std::fs::remove_file(&err.path) {
                Ok(_) => {
                    pruned_groups += 1;
                    notes.push(format!(
                        "已删除 群档 {name}（主键 {id} 的纯副本，渲染字节一致）"
                    ));
                }
                Err(e) => {
                    held_groups += 1;
                    notes.push(format!("删除 群档 {name} 失败：{e}"));
                }
            },
            Some(id) => {
                pruned_groups += 1;
                notes.push(format!(
                    "将删除 群档 {name}（主键 {id} 的纯副本，渲染字节一致）"
                ));
            }
            None => {
                held_groups += 1;
                notes.push(format!(
                    "不代删 群档 {name}：与留下的那条主键不同或内容不一致（真取舍，见 --probe 逐条原因）"
                ));
            }
        }
    }

    PruneReport {
        residual_roles: roles_now.errors.len().saturating_sub(pruned_roles),
        residual_groups: groups_now.errors.len().saturating_sub(pruned_groups),
        notes,
        pruned_roles,
        pruned_groups,
        held_roles,
        held_groups,
    }
}

/// 只读体检存量载体目录（`--probe`）。布局按 app 侧约定：`<root>/{roles,groups,tasks}`，
/// 传进来的若本身就是某一层的目录（含 `*.md`），也照该层读。
/// 输出是**观测**，不参与 pass/fail 计数——收口方向没定之前，把存量读不回当成闸口失败
/// 会让人误以为本轮改坏了数据。
fn probe_existing(root: &Path) {
    let pick = |sub: &str| {
        let nested = root.join(sub);
        if nested.is_dir() {
            nested
        } else {
            root.to_path_buf()
        }
    };
    println!("== probe（只读）：{} ==", root.display());

    let roles_dir = pick("roles");
    let roles = load_roles_dir(&roles_dir);
    println!("[roles] 目录 {}", roles_dir.display());
    println!("  结论：{}", roles.summary());
    for (i, role) in roles.roles.iter().enumerate() {
        let want = role_filename(&role.name, role.id.as_str());
        let got = roles.files.get(i).cloned().unwrap_or_default();
        println!(
            "  可读 档={}{} id={:?}（{} 字{}）名={:?} 人设 {} 字",
            got,
            if got == want {
                String::new()
            } else {
                format!("（旧载体：写路径会用 {want}）")
            },
            role.id.as_str(),
            role.id.as_str().chars().count(),
            if is_legacy_truncated_id(role.id.as_str()) {
                "，旧版截断档"
            } else {
                ""
            },
            role.name,
            role.persona.chars().count(),
        );
    }
    for err in &roles.errors {
        println!(
            "  被拒 {}：{}",
            err.path.file_name().unwrap_or_default().to_string_lossy(),
            err.reason
        );
    }

    let groups_dir = pick("groups");
    let groups = load_groups_dir(&groups_dir);
    println!("[groups] 目录 {}", groups_dir.display());
    println!("  结论：{}", groups.summary());
    for (i, g) in groups.groups.iter().enumerate() {
        // 报**实际档名**，并标出它是否就是写路径会算出的那个（不是 = 旧载体，
        // 改名/删除都找不回这条，正是「一个群两份真相」的残留形状）。
        let want = group_filename(&g.display_name, g.id.as_str());
        let got = groups.files.get(i).cloned().unwrap_or_default();
        println!(
            "  可读 档={}{} id={:?} 名={:?} cwd={:?}（归一后 {:?}）成员 {:?}",
            got,
            if got == want {
                String::new()
            } else {
                format!("（旧载体：写路径会用 {want}）")
            },
            g.id.as_str(),
            g.display_name,
            g.cwd,
            canonical_cwd(&g.cwd),
            g.members
                .iter()
                .map(|m| m.agent_id.as_str())
                .collect::<Vec<_>>(),
        );
        match thread_path(&root.join("threads"), g) {
            Ok(path) => println!(
                "    线程档 {}（{}）",
                path.display(),
                if path.exists() { "已存在" } else { "尚无" }
            ),
            Err(e) => println!("    线程档不可寻址：{}", e.reason),
        }
    }
    for err in &groups.errors {
        println!(
            "  被拒 {}：{}",
            err.path.file_name().unwrap_or_default().to_string_lossy(),
            err.reason
        );
    }

    // 归属体检：拿每个成员在该群自己登记的 cwd 上问一次 `group_for`。
    // 期望永远是 Found(本群)；给出 Ambiguous 就是「同一 agent 在同一目录上占多个群」，
    // 即接力会被归属判据卡住的那些数据（R-3：这件事必须在数据上看得见）。
    println!("[归属] 逐成员 × 本群 cwd：");
    let all: Vec<&Group> = groups.groups.iter().collect();
    let mut collisions = 0usize;
    for g in &groups.groups {
        for m in &g.members {
            match group_for(all.iter().copied(), m.agent_id.as_str(), Some(&g.cwd)) {
                GroupMatch::Found(hit) if hit.id == g.id => {}
                GroupMatch::Found(hit) => {
                    collisions += 1;
                    println!(
                        "  串群：agent {:?} 在 {:?} 的 cwd 上算到别的群 {:?}",
                        m.agent_id, g.display_name, hit.display_name
                    );
                }
                GroupMatch::Ambiguous(cands) => {
                    collisions += 1;
                    println!(
                        "  歧义：agent {:?} 在群 {:?} 的 cwd {:?} 上同时命中 {:?} → 该群接力会被拒",
                        m.agent_id,
                        g.display_name,
                        g.cwd,
                        cands
                            .iter()
                            .map(|c| c.display_name.as_str())
                            .collect::<Vec<_>>()
                    );
                }
                GroupMatch::None => {
                    collisions += 1;
                    println!(
                        "  落空：agent {:?} 在群 {:?} 上查不到归属",
                        m.agent_id, g.display_name
                    );
                }
            }
        }
    }
    if collisions == 0 && !groups.groups.is_empty() {
        println!("  无歧义：每个成员在本群登记的 cwd 上都唯一命中该群");
    }
    // 一群一目录：加载侧直接给出的冲突对（含两个档名与那个归一后目录）。
    // 上面 [归属] 那段是"按成员问一次判据"的间接观测，这段是"两两比目录"的直接结论，
    // 两者互为交叉验证：目录撞了但成员不重叠时，只有这里会报出来。
    println!("[同目录] 一个目录上挂了几个群：");
    if groups.groups.is_empty() {
        println!("  （无群档，跳过）");
    } else if groups.conflicts.is_empty() {
        println!("  无冲突：每个归一后目录上最多一个群");
    } else {
        for c in &groups.conflicts {
            println!("  冲突：{}", c.reason);
        }
    }
    println!(
        "[tasks] 目录 {}：{}",
        pick("tasks").display(),
        if pick("tasks").is_dir() {
            let t = panel_agent_group::tasks_file::load_tasks_dir(&pick("tasks"));
            format!("{} 条可读、{} 条被拒", t.board.tasks.len(), t.errors.len())
        } else {
            "目录不存在（尚无任务板）".to_owned()
        }
    );
    println!("（probe 不写盘、不计入 pass/fail；本轮结论仍以空目录闸口运行为准）");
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
