#!/bin/sh
# Build all plugins and install the VST3s: ./install.sh [dir]
set -e
dir=${1:-~/.vst3}
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
cd "$(dirname "$0")"

cargo bundle-all
for plugin in target/bundled/*.vst3; do
    name=$(basename "$plugin")
    # Not overwritten in place: that can crash a DAW that has the plugin loaded.
    rm -rf "$dir/$name"
    cp -r "$plugin" "$dir/"
    echo "Installed $dir/$name"
done
