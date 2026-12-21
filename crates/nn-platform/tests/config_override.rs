//! 独立测试二进制：验证 `override_config_dir` 能把配置目录重定向到临时目录。

use std::path::PathBuf;

#[test]
fn override_config_dir_redirects_config_dir() {
    let dir = std::env::temp_dir().join(format!(
        "nn-platform-config-override-{}",
        std::process::id()
    ));
    assert!(
        nn_platform::override_config_dir(dir.clone()),
        "首次覆盖应生效"
    );
    assert_eq!(nn_platform::config_dir(), dir);
    // 仅首次生效：后续调用返回 false，不改变已设定的目录。
    assert!(!nn_platform::override_config_dir(PathBuf::from(
        "/tmp/should-not-apply"
    )));
    assert_eq!(nn_platform::config_dir(), dir);
}
