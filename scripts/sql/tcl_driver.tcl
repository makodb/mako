# Usage: testfixture driver.tcl original FILE
#        tclsh driver.tcl control|model FILE BINDING OPTIONS
# Source unmodified .test files. Record do_test events before testfixture's
# extra final memory check, which has no matching Mako assertion.
lassign $argv provider argv0 binding options
set argv {}
set argc 0
set testdir [file dirname $argv0]
set events [open events.tsv w]
fconfigure $events -buffering line -encoding utf-8
proc event {kind name} {
    puts $::events "$kind\t[binary encode hex [encoding convertto utf-8 $name]]"
}
proc start_case {cmd op} {
    set name [lindex $cmd 1]
    fix_testname name
    lappend ::case_stack [list $name $::TC(errors)]
    event begin $name
}
proc end_case {cmd code result op} {
    lassign [lindex $::case_stack end] name errors
    set ::case_stack [lrange $::case_stack 0 end-1]
    event [expr {$code || $::TC(errors) != $errors ? "fail" : "pass"}] $name
}
proc observe {} {
    trace add execution do_test enter start_case
    trace add execution do_test leave end_case
    trace add execution omit_test enter {apply {{cmd op} {event omit [lindex $cmd 1]}}}
    trace add execution finalize_testing enter {apply {{cmd op} {
        event finish [list $::TC(count) $::TC(errors)]
    }}}
}

if {$provider eq "original"} {
    trace add execution source leave {apply {{cmd code result op} {
        if {!$code && [file tail [lindex $cmd end]] eq "tester.tcl" && ![info exists ::observed]} {
            set ::observed 1
            observe
        }
    }}}
    source $argv0
    exit
}

load $binding Regression
source $options
if {$provider eq "model"} {
    # Redirect each database open, including separate :memory: connections,
    # into the shared transactional KV model. Reopens retain their catalog
    # until the test deletes the file. No SQLite database files are created.
    rename sqlite3 binding_open
    proc sqlite3 {args} {
        if {[llength $args] >= 2 && ![string match -* [lindex $args 0]]} {
            set path [lindex $args 1]
            if {$path in {{} :memory:}} {
                set name [mako_catalog]
            } else {
                if {[string match file:* $path]} {error "unsupported URI $path"}
                set key [file normalize $path]
                if {![info exists ::catalogs($key)]} {
                    set ::catalogs($key) [mako_catalog]
                }
                set name $::catalogs($key)
            }
            lset args 1 $name
        }
        return [uplevel 1 [list binding_open {*}$args]]
    }
    trace add execution file leave {apply {{cmd code result op} {
        if {!$code && [lindex $cmd 1] eq "delete"} {
            foreach path [lrange $cmd 2 end] {
                if {$path ni {-force --}} {
                    unset -nocomplain ::catalogs([file normalize $path])
                }
            }
        }
    }}}
}

proc sqlite3_db_config {db setting value} {
    set setting [string tolower $setting]
    regsub {^sqlite_dbconfig_} $setting {} setting
    return [$db config $setting $value]
}

# Bootstrap only the Tcl layer. Omit SQLite-private allocator, VFS,
# parser-debug and automatic test extension setup. Keep the upstream
# comparisons, capabilities, counters and SQL helpers.
set fd [open $testdir/tester.tcl]
set setup [read $fd]
close $fd
foreach line {
    {sqlite3_test_control_pending_byte 0x0010000}
    {  sqlite3_shutdown}
    {  install_malloc_faultsim 1}
    {  sqlite3_initialize}
    {  autoinstall_test_functions}
    {sqlite3_soft_heap_limit64 $cmdlinearg(soft-heap-limit)}
    {sqlite3_hard_heap_limit64 $cmdlinearg(hard-heap-limit)}
    {sqlite3_config_memstatus 1}
    {  sqlite3_memdebug_settitle $name}
    {database_never_corrupt}
    {extra_schema_checks 1}
} {
    set target "\n$line\n"
    if {[string first $target $setup] < 0} {error "missing tester setup: $line"}
    set setup [string map [list $target "\n"] $setup]
}
eval $setup
unset setup
proc finalize_testing {} {
    if {$::provider eq "model"} {mako_finish}
    exit [expr {$::TC(errors) != 0}]
}
observe
source $argv0
error "test file returned without finish_test"
