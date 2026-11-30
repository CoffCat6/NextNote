# NextNote rpm spec（由 scripts/package-rpm.sh 从此模板生成）
Name:           nextnote
Version:        @VERSION@
Release:        1%{?dist}
Summary:        本地优先、GPU 加速的纯文本 / 代码编辑器
License:        MIT OR Apache-2.0
URL:            https://github.com/CoffCat/nextnote
AutoReqProv:    no

%description
基于 Rust + GPUI（Zed 同款 GPU 渲染框架）的纯文本 / 代码编辑器。

%prep

%build

%install
mkdir -p %{buildroot}%{_bindir} %{buildroot}%{_datadir}/applications %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
install -m 755 %{_topdir}/SOURCES/nextnote %{buildroot}%{_bindir}/nextnote
# TODO(M3)：assets 目录尚未建立——assets/nextnote.desktop 与 assets/nextnote.svg 由 package-rpm.sh 复制进 SOURCES。
install -m 644 %{_topdir}/SOURCES/nextnote.desktop %{buildroot}%{_datadir}/applications/nextnote.desktop
install -m 644 %{_topdir}/SOURCES/nextnote.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/nextnote.svg

%files
%{_bindir}/nextnote
%{_datadir}/applications/nextnote.desktop
%{_datadir}/icons/hicolor/scalable/apps/nextnote.svg

%changelog
