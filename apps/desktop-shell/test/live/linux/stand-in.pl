#!/usr/bin/perl
use strict;
use warnings;

=head1 A stand-in for Claude Code in a terminal

It draws that program's input box, keeps what is typed or pasted in it, and answers each line on a
carriage return with the line backwards in capitals, which is a word nobody typed. Above the box is
a band that turns from red to blue and back with every key. The line "flood N" prints N numbered
lines as fast as the terminal takes them and then turns the band green, and "/exit" ends it. With
"--version" it says a version and ends.

=cut

if (grep { $_ eq "--version" || $_ eq "-v" } @ARGV) {
    print "2.1.0 (Claude Code)\n";
    exit 0;
}
exit 0 unless -t STDIN && -t STDOUT;
system("/usr/bin/stty", "raw", "-echo");
$| = 1;

my ($held, $said, $keys, $band) = ("", "", 0, undef);

sub draw {
    my $color = $band // ($keys % 2 ? "30;80;220" : "220;40;40");
    my $room = " " x 40;
    my $row = "\x1b[48;2;${color}m$room\x1b[0m\x1b[K\r\n";
    my $rule = "\xe2\x94\x80" x 20;
    print "\x1b[?2026h\x1b[H\x1b[K\r\nstand-in ready\x1b[K\r\nsaid: $said\x1b[K\r\n", $row x 3,
        "$rule\x1b[K\r\n\xe2\x9d\xaf $held\x1b[K\r\n$rule\x1b[K\r\nbypass permissions on\x1b[J\x1b[?2026l";
}

sub flood {
    my ($count) = @_;
    my $line = "the quick brown fox jumps over the lazy dog 0123456789 ";
    my $part = "";
    for my $at (1 .. $count) {
        $part .= "$at $line\r\n";
        if (length $part > 32768) { print $part; $part = "" }
    }
    print "$part\x1b[2J";
    $band = "20;200;60";
}

sub answer {
    my ($line) = @_;
    $band = undef;
    if ($line eq "/exit") { print "\x1b[2J\x1b[H\x1b[?25h\x1b[?2004l"; exit 0 }
    flood($1) if $line =~ /^flood (\d{1,8})$/;
    $said = uc reverse $line;
}

$SIG{WINCH} = sub { print "\x1b[2J"; draw() };
print "\x1b[?2004h\x1b[?25l\x1b[2J";
draw();
while (1) {
    my $count = sysread(STDIN, my $got, 65536);
    next if !defined $count && $!{EINTR};
    last unless $count;
    $keys += 1;
    $got =~ s/\x1b\[20[01]~//g;
    while ($got =~ s/^([^\r]*)\r//) {
        my $line = $held . $1;
        $held = "";
        $line =~ s/[^\x20-\x7e]//g;
        answer($line) if length $line;
    }
    $got =~ s/\x1b(?:\[[0-9;?<]*[A-Za-z~]|.)?//g;
    $held = "" if $got =~ /\x03/;
    chop $held while $got =~ s/\x7f//;
    $got =~ s/[^\x20-\x7e]//g;
    $held .= $got;
    $held = substr($held, 0, 300);
    draw();
}
