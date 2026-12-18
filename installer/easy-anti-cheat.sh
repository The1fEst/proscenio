EAC_KERNEL=linux-cachyos-eac
EAC_CERTIFICATE=/usr/share/cachyos-eac/cachyos-eac-ca.crt
EAC_PACKAGES=(systemd-boot-cachyos-signed cachyos-eac-signing-key)
EAC_KERNEL_OPTIONS="lockdown=integrity lsm=landlock,lockdown,yama,integrity,bpf iommu.passthrough=0 intel_iommu=on \
module.sig_enforce=1 sysctl.kernel.kexec_load_disabled=1"
ACPI_TABLES=/sys/firmware/acpi/tables

is_eac_kernel() {
  [[ $KERNEL == "$EAC_KERNEL" ]]
}

choose_eac_boot_files() {
  [[ $SECURE_BOOT == yes ]] ||
    fail "KERNEL: $EAC_KERNEL needs SECURE_BOOT=yes, Easy Anti-Cheat accepts it only with Secure Boot on."
  ESP_DIRECTORY=/boot
  KERNEL_IMAGE=/boot/vmlinuz-$KERNEL
  BOOT_LOADER_COPIES=("${BOOT_LOADER_COPIES[@]/#\/efi//boot}")
  SIGNATURE_CHECK="sudo less $LOG"
  ENROLLMENT_OPTIONS+=(--custom)
}

check_eac_requirements() {
  has_usable_tpm ||
    fail "KERNEL: $EAC_KERNEL needs a TPM 2, and this computer has none that works. Nothing was changed."
  if [[ ! -e $ACPI_TABLES/DMAR && ! -e $ACPI_TABLES/IVRS ]]; then
    NOTES+=("Easy Anti-Cheat needs the IOMMU, which is off in the firmware or missing. Turn it on there, it is called
IOMMU, AMD-Vi or Intel VT-d.")
  fi
}

write_eac_boot_files() {
  cat >"$TARGET/etc/mkinitcpio.d/$KERNEL.preset" <<PRESET
ALL_kver="$KERNEL_IMAGE"
PRESETS=('default')
default_image="/boot/initramfs-$KERNEL.img"
PRESET
  mkdir -p "$TARGET/boot/loader/entries"
  printf 'default %s.conf\neditor no\n' "$KERNEL" >"$TARGET/boot/loader/loader.conf"
  cat >"$TARGET/boot/loader/entries/$KERNEL.conf" <<ENTRY
title Arch Linux ($KERNEL)
linux /vmlinuz-$KERNEL
initrd /initramfs-$KERNEL.img
options $1 quiet $EAC_KERNEL_OPTIONS
ENTRY
}

are_eac_files_signed() {
  local file signature_count
  for file in "$KERNEL_IMAGE" "${BOOT_LOADER_COPIES[@]}"; do
    signature_count=$(run_in_target sbverify --list "$file" | grep -c '^signature ') || true
    if [[ $signature_count != 1 ]] || ! run_in_target sbverify --cert "$EAC_CERTIFICATE" "$file"; then
      echo "$file does not have the signature of CachyOS and no other."
      return 1
    fi
  done
}
