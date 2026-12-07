#!/usr/bin/env bash
# HE-AAC (T4.12, achado A8): compila o plugin `fdkaac` do GStreamer, que o Ubuntu não
# empacota porque a libfdk-aac não é software livre. Usa os fontes da mesma versão do
# GStreamer instalado e a libfdk-aac 2.0.3 completa, embutida no plugin (achado A14: a
# libfdk-aac-dev do Ubuntu vem sem SBR e não codifica HE-AAC: "Unable to set AOT 5").
#
# Uso: packaging/fdkaac/build.sh [diretório de saída]   (padrão: target/gst-plugins)
# Instalação no servidor: o .deb copia o .so para /usr/lib/morfeu/gstreamer-1.0 e a
# unidade do worker põe esse diretório no GST_PLUGIN_PATH.
#
# Atenção ao licenciamento: a libfdk-aac tem licença própria (não GPL) e o AAC é coberto
# por patentes; distribuir o binário exige conferir com o jurídico (STATUS.md).
set -euo pipefail
OUT="${1:-$(cd "$(dirname "$0")/../.." && pwd)/target/gst-plugins}"
VER="$(pkg-config --modversion gstreamer-1.0)"
FDK_VER=v2.0.3
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
git -C "$WORK" clone -q --depth 1 --branch "$FDK_VER" https://github.com/mstorsjo/fdk-aac.git fdk
cmake -S "$WORK/fdk" -B "$WORK/fdk/build" -DBUILD_SHARED_LIBS=OFF \
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$WORK/fdk-inst" > /dev/null
cmake --build "$WORK/fdk/build" -j"$(nproc)" > /dev/null
cmake --install "$WORK/fdk/build" > /dev/null
git -C "$WORK" clone -q --depth 1 --branch "$VER" --filter=blob:none --sparse \
  https://github.com/GStreamer/gstreamer.git src
git -C "$WORK/src" sparse-checkout set subprojects/gst-plugins-bad/ext/fdkaac
SRC="$WORK/src/subprojects/gst-plugins-bad/ext/fdkaac"
touch "$WORK/config.h"
mkdir -p "$OUT"
# shellcheck disable=SC2046
cc -shared -fPIC -O2 -o "$OUT/libgstfdkaac.so" \
  -I"$WORK" -DHAVE_CONFIG_H -DHAVE_FDK_AAC_0_1_4 -DHAVE_FDK_AAC_2_0_0 \
  -DPACKAGE='"gst-plugins-bad"' -DVERSION="\"$VER\"" \
  -DGST_PACKAGE_NAME='"GStreamer Bad Plug-ins (Morfeu)"' \
  -DGST_PACKAGE_ORIGIN='"https://github.com/tvatalaia/Morfeu"' \
  -DGST_LICENSE='"LGPL"' -DGST_API_VERSION='"1.0"' \
  -I"$WORK/fdk-inst/include" \
  "$SRC"/gstfdkaac.c "$SRC"/gstfdkaacenc.c "$SRC"/gstfdkaacdec.c "$SRC"/gstfdkaacplugin.c \
  "$WORK/fdk-inst/lib/libfdk-aac.a" -lm \
  $(pkg-config --cflags --libs gstreamer-audio-1.0 gstreamer-pbutils-1.0)
echo "plugin: $OUT/libgstfdkaac.so"
GST_PLUGIN_PATH="$OUT" gst-inspect-1.0 fdkaacenc > /dev/null && echo "fdkaacenc ok"
