#!/bin/perl
# ABOUTME: Permit ALSA control reads and direct PCM selection in the x86_64 fixture.
# ABOUTME: Deny every other kernel control operation to the owner and its descendants.

# The frozen guest binaries use Linux x86_64. The parent already set no_new_privs.
my $load_word = 0x20;
my $jump_equal = 0x15;
my $and = 0x54;
my $return = 0x06;
my $allow = 0x7fff0000;
my $deny = 0x00050001; # SECCOMP_RET_ERRNO | EPERM
my @code = (
    [$load_word, 0, 0, 0],             # seccomp_data.nr
    [$jump_equal, 1, 0, 16],           # ioctl
    [$return, 0, 0, $allow],
    [$load_word, 0, 0, 24],            # Low 32 bits of args[1], the ioctl request
    [$and, 0, 0, 0xff00],
    [$jump_equal, 1, 0, 0x5500],       # ALSA control type 'U'
    [$return, 0, 0, $allow],
    [$load_word, 0, 0, 24],
    [$and, 0, 0, 0xff],
);
# Version/card info, element list/info/read, TLV read, PCM next/info/prefer-subdevice.
# The preference applies only to this file handle; it cannot set a mixer element.
for my $request (0x00, 0x01, 0x10, 0x11, 0x12, 0x1a, 0x30, 0x31, 0x32) {
    push @code, [$jump_equal, 0, 1, $request], [$return, 0, 0, $allow];
}
push @code, [$return, 0, 0, $deny];
my $instructions = join '', map { pack('S<CCL<', @$_) } @code;
my $program = pack('S<x6P', scalar @code, $instructions);
syscall(317, 1, 0, $program) == 0 or die "guest seccomp setup: $!";

# Exercise the permission boundary using an invalid descriptor before opening any device.
for my $request (0x5513, 0x551b, 0x551c, 0x5517, 0x5519) {
    syscall(16, -1, $request, 0) == -1 && $! == 1 or die "mutation guard missing";
}
syscall(16, -1, 0x5512, 0) == -1 && $! == 9 or die "read guard invalid";
print "MIXER_MUTATION_GUARD inherited=1 blocked_invalid_fd=5 allowed_read_invalid_fd=1\n";
exec @ARGV or die "guest workload: $!";
