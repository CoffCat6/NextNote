# NextNote rpm spec（由 scripts/package-rpm.sh 从此模板生成）
Name:           nextnote
Version:        @VERSION@
Release:        1%{?dist}
Summary:        本地优先、GPU 加速的纯文本 / 代码编辑器
License:        MIT OR Apache-2.0
URL:            https://github.com/CoffCat6/NextNote
AutoReqProv:    no
Requires:       alsa-lib >= 1.2
Requires:       freetype >= 2.10
Requires:       fontconfig >= 2.13
Requires:       openssl-libs >= 3.0
Requires:       vulkan-loader >= 1.2
Requires:       wayland-client >= 1.20
Requires:       libX11 >= 1.7
Requires:       libxcb >= 1.14
Requires:       libxcb-shape0
Requires:       libxcb-xfixes0
Requires:       libxkbcommon >= 1.0

%description
基于 Rust + GPUI（Zed 同款 GPU 渲染框架）的纯文本 / 代码编辑器。

%prep

%build

%install
mkdir -p %{buildroot}%{_bindir} %{buildroot}%{_datadir}/applications \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps \
    %{buildroot}%{_datadir}/metainfo
install -m 755 %{_topdir}/SOURCES/nextnote %{buildroot}%{_bindir}/nextnote
install -m 644 %{_topdir}/SOURCES/nextnote.desktop %{buildroot}%{_datadir}/applications/nextnote.desktop
install -m 644 %{_topdir}/SOURCES/io.github.CoffCat6.NextNote.metainfo.xml %{buildroot}%{_datadir}/metainfo/io.github.CoffCat6.NextNote.metainfo.xml
install -m 644 %{_topdir}/SOURCES/icons/hicolor/scalable/apps/nextnote.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/nextnote.svg
%{nil}
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/16x16/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/16x16/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/16x16/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/22x22/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/22x22/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/22x22/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/24x24/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/24x24/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/24x24/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/32x32/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/32x32/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/32x32/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/48x48/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/48x48/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/48x48/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/64x64/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/64x64/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/64x64/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/128x128/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/128x128/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/128x128/apps/nextnote.png
mkdir -p %{buildroot}%{_datadir}/icons/hicolor/256x256/apps
install -m 644 %{_topdir}/SOURCES/icons/hicolor/256x256/apps/nextnote.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/nextnote.png

%files
%{_bindir}/nextnote
%{_datadir}/applications/nextnote.desktop
%{_datadir}/metainfo/io.github.CoffCat6.NextNote.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/nextnote.svg
%{_datadir}/icons/hicolor/16x16/apps/nextnote.png
%{_datadir}/icons/hicolor/22x22/apps/nextnote.png
%{_datadir}/icons/hicolor/24x24/apps/nextnote.png
%{_datadir}/icons/hicolor/32x32/apps/nextnote.png
%{_datadir}/icons/hicolor/48x48/apps/nextnote.png
%{_datadir}/icons/hicolor/64x64/apps/nextnote.png
%{_datadir}/icons/hicolor/128x128/apps/nextnote.png
%{_datadir}/icons/hicolor/256x256/apps/nextnote.png

%changelog
* Mon Dec 21 2026 NextNote contributors <dev@nextnote.local> - 0.1.0-1
- 首个可分发版本（M1 MVP + 工具箱）
