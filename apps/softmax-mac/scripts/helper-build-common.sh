#!/usr/bin/env bash
# Shared host/universal Rust helper build & lipo verification logic.
# Expects caller to have set CARGO_TARGET_DIR and HOST_ONLY ("0" or "1").
# Args: <manifest_path> <package> <bin_name> <destination> <cargo_extra_args_csv> <feature_check>
package_rust_helper() {
  local manifest="$1"
  local pkg="$2"
  local bin_name="$3"
  local destination="$4"
  local extra_csv="${5:-}"
  local feature_check="${6:-0}"
  local feature_validator="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/browser_host_features.py"

  local receiver_validator="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/router_receiver_features.py"

  local targets=(aarch64-apple-darwin x86_64-apple-darwin)
  local profile_flag="--release"
  local profile_dir="release"

  if [[ "${HOST_ONLY:-0}" == "1" ]]; then
    if [[ -n "${SOFTMAX_CI_PREBUILT_HELPER_DIR:-}" ]]; then
      local prebuilt="$SOFTMAX_CI_PREBUILT_HELPER_DIR/$bin_name"
      if [[ "$feature_check" == "router-receiver" ]]; then
        prebuilt="$SOFTMAX_CI_PREBUILT_HELPER_DIR/coglet-router-receiver"
      fi
      [[ -f "$prebuilt" ]] || { echo "missing prebuilt helper: $prebuilt" >&2; exit 1; }
      mkdir -p "$(dirname "$destination")"
      local staging
      staging="$(mktemp "$(dirname "$destination")/.${bin_name}.XXXXXX")"
      trap 'rm -f "'"$staging"'"' EXIT
      cp "$prebuilt" "$staging"
      local host_arch
      host_arch="$(uname -m)"
      [[ "$host_arch" == "aarch64" ]] && host_arch="arm64"
      lipo "$staging" -verify_arch "$host_arch"
      chmod 755 "$staging"
      if [[ "$feature_check" == "1" ]]; then
        local features
        features="$("$staging" --features)"
        [[ "$features" == "engine=wamr "* ]] || { echo "$bin_name lacks the WAMR engine: $features" >&2; exit 1; }
      fi
      if [[ "$feature_check" == "browser-installed-host" ]]; then
        python3 "$feature_validator" "$staging"
      fi
      if [[ "$feature_check" == "router-receiver" ]]; then
        python3 "$receiver_validator" "$staging"
      fi
      mv -f "$staging" "$destination"
      trap - EXIT
      return 0
    fi
    # Test / local-dev fast path: single host arch only; release builds never set HOST_ONLY.
    targets=("$(rustc -vV | sed -n 's/^host: //p')")
    if [[ "${COGLET_HELPER_DEV_DEBUG:-}" == "1" ]]; then
      profile_flag="--profile"
      profile_dir="debug"
    fi
  fi

  local cargo_args=(build --locked --manifest-path "$manifest" -p "$pkg" --bin "$bin_name")
  if [[ "$profile_flag" == "--profile" ]]; then
    cargo_args+=(--profile dev)
  else
    cargo_args+=(--release)
  fi
  if [[ -n "$extra_csv" ]]; then
    local IFS=','
    local extra
    read -ra extra <<< "$extra_csv"
    cargo_args+=("${extra[@]}")
  fi

  # One Cargo call for every architecture shares build scripts and proc macros
  # and compiles the slices in parallel.
  local target
  for target in "${targets[@]}"; do cargo_args+=(--target "$target"); done
  cargo "${cargo_args[@]}"
  for target in "${targets[@]}"; do
    if [[ "$feature_check" == "router-receiver" ]]; then
      local receiver_arch="${target%%-*}"
      [[ "$receiver_arch" == "aarch64" ]] && receiver_arch="arm64"
      python3 "$receiver_validator" "$CARGO_TARGET_DIR/$target/$profile_dir/$bin_name" --architecture "$receiver_arch"
    fi
    if [[ "$feature_check" == "browser-installed-host" ]]; then
      python3 "$feature_validator" "$CARGO_TARGET_DIR/$target/$profile_dir/$bin_name"
    fi
  done

  mkdir -p "$(dirname "$destination")"
  # A failed build/merge never replaces an existing bundled helper.
  local staging
  staging="$(mktemp "$(dirname "$destination")/.${bin_name}.XXXXXX")"
  trap 'rm -f "'"$staging"'"' EXIT

  if [[ "${#targets[@]}" == 1 ]]; then
    cp "$CARGO_TARGET_DIR/${targets[0]}/$profile_dir/$bin_name" "$staging"
    local host_arch="${targets[0]%%-*}"
    [[ "$host_arch" == "aarch64" ]] && host_arch="arm64"
    lipo "$staging" -verify_arch "$host_arch"
  else
    lipo -create \
      "$CARGO_TARGET_DIR/aarch64-apple-darwin/$profile_dir/$bin_name" \
      "$CARGO_TARGET_DIR/x86_64-apple-darwin/$profile_dir/$bin_name" \
      -output "$staging"
    lipo "$staging" -verify_arch arm64
    lipo "$staging" -verify_arch x86_64
  fi

  chmod 755 "$staging"
  if [[ "$feature_check" == "1" ]]; then
    local features
    features="$("$staging" --features)"
    [[ "$features" == "engine=wamr "* ]] || { echo "$bin_name lacks the WAMR engine: $features" >&2; exit 1; }
  fi
  if [[ "$feature_check" == "browser-installed-host" ]]; then
    python3 "$feature_validator" "$staging"
  fi
  if [[ "$feature_check" == "router-receiver" ]]; then
    python3 "$receiver_validator" "$staging"
  fi
  mv -f "$staging" "$destination"
  trap - EXIT
}