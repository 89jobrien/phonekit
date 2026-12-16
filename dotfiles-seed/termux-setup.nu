#!/usr/bin/env nu
# Fresh-Termux bring-up: packages, storage, SSH access, wake-lock, phonekit
# service units and boot persistence. Idempotent; safe to re-run.
#
# On the phone after a reinstall (paste the Mac pubkey once, then scp this over):
#   nu termux-setup.nu --mac-key '<paste the Mac public key line>'
#
# On a Mac against a scratch dir (no Termux commands run):
#   nu termux-setup.nu --prefix /tmp/p --home /tmp/h --mac-key 'dummy-key' --dry-run
#
# After this, the rest is Mac-driven: `phonekit-mac provision`.

def act [dry_run: bool, msg: string, body: closure] {
    if $dry_run {
        print $"  would: ($msg)"
    } else {
        print $"  + ($msg)"
        do $body
    }
}

def detect_tailnet_ip [] {
    let hits = (^ifconfig | lines | where ($it =~ 'inet 100\.'))
    if ($hits | is-empty) { return "" }
    let parsed = ($hits | first | parse --regex 'inet (100\.[0-9]+\.[0-9]+\.[0-9]+)')
    if ($parsed | is-empty) { return "" }
    $parsed | first | get capture0
}

def main [
    --mac-key: string = ""     # Mac SSH pubkey line to authorize (skipped when empty)
    --tailnet-ip: string = ""  # serve bind IP; auto-detected from a 100.x interface if empty
    --serve-port: int = 8399
    --prefix: path = ""        # Termux $PREFIX (default: $env.PREFIX)
    --home: path = ""          # Termux $HOME   (default: $env.HOME)
    --dry-run
    --skip-packages
] {
    let pfx = (if ($prefix | is-empty) {
        $env.PREFIX? | default "/data/data/com.termux/files/usr"
    } else {
        $prefix
    })
    let hme = (if ($home | is-empty) {
        $env.HOME? | default "/data/data/com.termux/files/home"
    } else {
        $home
    })
    let is_termux = ((($pfx | path join bin | path join pkg) | path exists))
    print $"termux-setup: prefix=($pfx) home=($hme) termux=($is_termux) dry-run=($dry_run)"

    # 1. Base packages (openssh is what makes remote access possible).
    let pkgs = [openssh git rsync curl age termux-services termux-api runit]
    if $skip_packages {
        print "  = packages: skipped (--skip-packages)"
    } else if $is_termux {
        act $dry_run $"pkg install -y ($pkgs | str join ' ')" { ^pkg install -y ...$pkgs }
    } else {
        print "  = packages: not Termux, skipped"
    }

    # 2. Shared storage symlink (DCIM/Notes access).
    let storage = ($hme | path join storage | path join shared)
    if ($storage | path exists) {
        print "  = storage: already linked"
    } else if $is_termux {
        act $dry_run "termux-setup-storage" { ^termux-setup-storage }
    } else {
        print "  = storage: not Termux, skipped"
    }

    # 3. Wake-lock so Samsung does not freeze the uid.
    if not $is_termux {
        print "  = wake-lock: not Termux, skipped"
    } else if ((which termux-wake-lock) | is-empty) {
        print "  = wake-lock: termux-wake-lock unavailable"
    } else {
        act $dry_run "termux-wake-lock" { ^termux-wake-lock }
    }

    # 4. SSH: host keys, authorized_keys, sshd service.
    let ssh_dir = ($hme | path join .ssh)
    let auth_keys = ($ssh_dir | path join authorized_keys)
    let no_host_keys = (glob ($pfx | path join "etc" "ssh" "ssh_host_*_key") | is-empty)
    if $no_host_keys {
        act $dry_run "ssh-keygen -A (missing host keys)" { ^ssh-keygen -A }
    } else {
        print "  = host keys: present"
    }
    let existing_keys = (if ($auth_keys | path exists) { open --raw $auth_keys } else { "" })
    if ($mac_key | is-empty) {
        print "  = authorized_keys: no --mac-key given, left as is"
    } else if ($existing_keys | lines | any {|l| ($l | str trim) == ($mac_key | str trim) }) {
        print "  = authorized_keys: key already present"
    } else {
        act $dry_run "append Mac key to authorized_keys" {
            mkdir $ssh_dir
            let joined = (if ($existing_keys | is-empty) or ($existing_keys =~ '\n$') {
                $existing_keys + ($mac_key | str trim) + "\n"
            } else {
                $existing_keys + "\n" + ($mac_key | str trim) + "\n"
            })
            $joined | save --force $auth_keys
            ^chmod 700 $ssh_dir
            ^chmod 600 $auth_keys
        }
    }

    let service_dir = ($pfx | path join var | path join service)
    if $is_termux {
        if ((which runsvdir) | is-empty) {
            print "  = runsvdir: unavailable (termux-services not installed)"
        } else if ((^pgrep -x runsvdir | complete | get exit_code) != 0) {
            act $dry_run "start runsvdir" { ^sh -c $"runsvdir ($service_dir) >/dev/null 2>&1 &" }
        } else {
            print "  = runsvdir: already running"
        }
        let sshd_dir = ($service_dir | path join sshd)
        if ($sshd_dir | path exists) {
            act $dry_run "sv-enable sshd + sv up sshd" {
                ^sv-enable sshd
                ^sv up sshd
            }
        } else {
            print "  = sshd unit: absent (termux-services not installed?)"
        }
    }

    # 5. phonekit service units (down until the binary exists).
    let bin = ($pfx | path join bin | path join phonekit)
    for unit in [watch serve] {
        let dir = ($service_dir | path join $"phonekit-($unit)")
        let run = ($dir | path join run)
        let content = $"#!($pfx)/bin/sh\nexec phonekit ($unit) 2>&1\n"
        if (($run | path exists) and ((open --raw $run) == $content)) {
            print $"  = ($unit): run up to date"
        } else {
            act $dry_run $"write ($run)" {
                mkdir $dir
                $content | save --force $run
                ^chmod 700 $run
            }
        }
        if not ($bin | path exists) {
            act $dry_run $"touch ($dir)/down \(no binary yet\)" {
                "" | save --force ($dir | path join down)
            }
        }
    }

    # 6. phonekit config (never clobber an existing file).
    let ip = (if ($tailnet_ip | is-empty) { detect_tailnet_ip } else { $tailnet_ip })
    let toml = ($hme | path join .phonekit.toml)
    if ($toml | path exists) {
        print "  = .phonekit.toml: present, left as is"
    } else if ($ip | is-empty) {
        print "  = .phonekit.toml: no tailnet IP detected; pass --tailnet-ip"
    } else {
        act $dry_run $"write ($toml) \(serve_addr ($ip):($serve_port)\)" {
            $"device_name = \"Galaxy S25\"\nserve_addr = \"($ip):($serve_port)\"\ntile_fetch_enabled = true\n" | save --force $toml
        }
    }

    # 7. Termux:Boot persistence.
    let boot_dir = ($hme | path join .termux | path join boot)
    let boot = ($boot_dir | path join phonekit.sh)
    let boot_content = $"#!/usr/bin/env sh\ntermux-wake-lock 2>/dev/null\nrunsvdir ($service_dir) >/dev/null 2>&1 &\n"
    if ($boot | path exists) {
        print "  = boot script: present"
    } else {
        act $dry_run $"write ($boot)" {
            mkdir $boot_dir
            $boot_content | save --force $boot
            ^chmod 700 $boot
        }
    }

    print "termux-setup: done. Next: phonekit-mac provision from the Mac (or bootstrap.sh on-phone fallback)."
}
