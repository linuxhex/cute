//! 同角色扩编命名纯函数（ADR §11）。
//!
//! app 层的 persona / skills / title 回落与 `spawn_worker` 编号生成共用本模块，
//! 禁止在 view/model 里再写一份「按最后一个 `-` 切割」的私货。

/// 每 role base 最多实例数（含基底原名）。与 ADR §11.6 对齐。
pub const MAX_ROLE_REPLICAS: u32 = 3;

/// 群总成员硬顶（含 coordinator）。与 ADR §11.6 对齐。
pub const MAX_GROUP_MEMBERS: usize = 16;

/// 剥实例后缀得到 role base。
///
/// **只**剥尾部 `-\d+`：
/// - `qa-2` → `qa`
/// - `product-manager-2` → `product-manager`（中间连字符保留）
/// - `product-manager` / `qa` → 原样
pub fn role_base_of(name: &str) -> &str {
    if let Some((head, tail)) = name.rsplit_once('-') {
        if !head.is_empty() && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            return head;
        }
    }
    name
}

/// 在已占用名字集合上生成下一实例名。
///
/// - 已有 `qa` → `Ok("qa-2")`
/// - 已有 `qa`/`qa-2` → `Ok("qa-3")`
/// - 已满 `MAX_ROLE_REPLICAS` → `Err("role_replica_cap_reached")`
/// - `base == "coordinator"` 或空 → `Err("cannot_spawn_coordinator_or_empty_base")`
pub fn next_instance_name<'a>(
    base: &str,
    existing_names: impl IntoIterator<Item = &'a str>,
) -> Result<String, &'static str> {
    if base == "coordinator" || base.is_empty() {
        return Err("cannot_spawn_coordinator_or_empty_base");
    }
    let mut occupied: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut has_base = false;
    for name in existing_names {
        if name == base {
            has_base = true;
            occupied.insert(1);
            continue;
        }
        if role_base_of(name) == base {
            if let Some((_, tail)) = name.rsplit_once('-') {
                if let Ok(n) = tail.parse::<u32>() {
                    if n >= 2 {
                        occupied.insert(n);
                    }
                }
            }
        }
    }
    if !has_base && occupied.is_empty() {
        return Ok(base.to_string());
    }
    if occupied.len() as u32 >= MAX_ROLE_REPLICAS {
        return Err("role_replica_cap_reached");
    }
    for n in 2..=MAX_ROLE_REPLICAS {
        if !occupied.contains(&n) {
            return Ok(format!("{base}-{n}"));
        }
    }
    Err("role_replica_cap_reached")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_base_of_strips_only_numeric_suffix() {
        assert_eq!(role_base_of("qa"), "qa");
        assert_eq!(role_base_of("qa-2"), "qa");
        assert_eq!(role_base_of("backend-3"), "backend");
        assert_eq!(role_base_of("product-manager"), "product-manager");
        assert_eq!(role_base_of("product-manager-2"), "product-manager");
        assert_eq!(role_base_of("product-manager-10"), "product-manager");
        assert_eq!(role_base_of("qa-beta"), "qa-beta");
        assert_eq!(role_base_of("frontend-"), "frontend-");
    }

    #[test]
    fn next_instance_name_skips_occupied_and_caps() {
        assert_eq!(next_instance_name("qa", ["qa"]).unwrap(), "qa-2");
        assert_eq!(next_instance_name("qa", ["qa", "qa-2"]).unwrap(), "qa-3");
        assert_eq!(
            next_instance_name("qa", ["qa", "qa-3"]).unwrap(),
            "qa-2",
            "应填补空洞编号"
        );
        assert_eq!(
            next_instance_name("qa", ["qa", "qa-2", "qa-3"]).unwrap_err(),
            "role_replica_cap_reached"
        );
        assert_eq!(
            next_instance_name("coordinator", [] as [&str; 0]).unwrap_err(),
            "cannot_spawn_coordinator_or_empty_base"
        );
        assert_eq!(
            next_instance_name("product-manager", ["product-manager"]).unwrap(),
            "product-manager-2"
        );
    }
}
