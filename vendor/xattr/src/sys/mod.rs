macro_rules! platforms {
    ($($($platform:expr);* => $module:ident),*) => {
        $(
            #[cfg(any($(target_os = $platform),*))]
            #[cfg_attr(not(any($(target_os = $platform),*)), allow(dead_code))]
            mod $module;

            #[cfg(any($(target_os = $platform),*))]
            pub use self::$module::*;

            // NextMD patch: 新版 libc 在 Linux 上移除了 ENOATTR 别名（即 ENODATA），
            // 这里按平台取正确常量；上游 xattr/zed-async-tar 修复后可移除本 vendor。
            // 注意必须保留外层平台组条件（any($(target_os = $platform),*)），
            // 否则其他平台组的宏展开也会在 Linux 上发出本常量导致重复定义。
            #[cfg(all(
                any($(target_os = $platform),*),
                any(target_os = "linux", target_os = "android"),
            ))]
            pub const ENOATTR: ::libc::c_int = ::libc::ENODATA;
            #[cfg(all(
                any($(target_os = $platform),*),
                not(any(target_os = "linux", target_os = "android")),
            ))]
            pub const ENOATTR: ::libc::c_int = ::libc::ENOATTR;
        )*

        #[cfg(all(feature = "unsupported", not(any($($(target_os = $platform),*),*))))]
        #[cfg_attr(any($($(target_os = $platform),*),*), allow(dead_code))]
        mod unsupported;

        #[cfg(all(feature = "unsupported", not(any($($(target_os = $platform),*),*))))]
        pub use self::unsupported::*;
        #[cfg(all(feature = "unsupported", not(any($($(target_os = $platform),*),*))))]
        pub const ENOATTR: ::libc::c_int = 0;


        /// A constant indicating whether or not the target platform is supported.
        ///
        /// To make programmer's lives easier, this library builds on all platforms.
        /// However, all function calls on unsupported platforms will return
        /// `io::Error`s.
        ///
        /// Note: If you would like compilation to simply fail on unsupported platforms,
        /// turn of the `unsupported` feature.
        pub const SUPPORTED_PLATFORM: bool = cfg!(any($($(target_os = $platform),*),*));
    }
}

platforms! {
    "android"; "linux"; "macos" => linux_macos,
    "freebsd"; "netbsd" => bsd
}
