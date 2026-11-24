#!/bin/sh
set -eu

if [ "$(id -u)" -eq 0 ]; then
    printf '%s\n' '请以日常账号运行此脚本。安装 LaunchDaemon 时会调用 sudo。' >&2
    exit 1
fi

source_binary=${1:-./netkeeper-uestc}
case "$source_binary" in
    /*) ;;
    *) source_binary="$PWD/$source_binary" ;;
esac

user_name=$(id -un)
config_path=$("$source_binary" config-path)
install_path=/usr/local/libexec/netkeeper-uestc
label=org.qglint.netkeeper-uestc
plist_path="/Library/LaunchDaemons/$label.plist"
log_path=/var/log/netkeeper-uestc.log
temp_dir=$(mktemp -d)
trap 'rm -rf "$temp_dir"' EXIT
plist="$temp_dir/$label.plist"

if [ ! -f "$config_path" ]; then
    "$source_binary" --config "$config_path" setup --cli
fi

plutil -create xml1 "$plist"
plutil -insert Label -string "$label" "$plist"
plutil -insert UserName -string "$user_name" "$plist"
plutil -insert ProgramArguments -array "$plist"
plutil -insert ProgramArguments.0 -string "$install_path" "$plist"
plutil -insert ProgramArguments.1 -string '--config' "$plist"
plutil -insert ProgramArguments.2 -string "$config_path" "$plist"
plutil -insert ProgramArguments.3 -string run "$plist"
plutil -insert KeepAlive -bool YES "$plist"
plutil -insert ThrottleInterval -integer 15 "$plist"
plutil -insert StandardOutPath -string "$log_path" "$plist"
plutil -insert StandardErrorPath -string "$log_path" "$plist"
plutil -lint "$plist"

sudo mkdir -p /usr/local/libexec
if [ ! -e "$log_path" ]; then
    sudo install -o root -g wheel -m 600 /dev/null "$log_path"
fi
if sudo launchctl print "system/$label" >/dev/null 2>&1; then
    sudo launchctl bootout "system/$label"
fi
sudo install -o root -g wheel -m 755 "$source_binary" "$install_path"
sudo install -o root -g wheel -m 644 "$plist" "$plist_path"
sudo launchctl enable "system/$label"
sudo launchctl bootstrap system "$plist_path"
sudo launchctl print "system/$label"
