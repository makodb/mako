"""Isolated startup settings for logical-session cache conformance checks."""
from pathlib import Path
import socket
import subprocess
import tempfile
from session_lifecycle_cases import session_lifecycle_commands
from session_activity_cases import session_activity
from plan_cache_session_cases import plan_cache_session_activity
from session_cache_cases import session_cache_lifecycle
from session_listing_cases import session_listing_cases, session_listing_lifecycle
from session_background_cases import session_background, session_capacity
from session_kill_cases import session_kill_commands, session_kill_cursors, session_kill_persistence
from session_interrupt_cases import session_interrupt_operations, session_interrupt_cursors
from session_refresh_concurrency_cases import session_refresh_concurrency
from session_write_concurrency_cases import session_write_concurrency
from session_negotiation_cases import session_startup, session_driver
from transaction_command_cases import transaction_commands
from transaction_command_raw_cases import transaction_raw_commands
from transaction_command_session_cases import transaction_session_effects, transaction_driver
from transaction_shared_metadata_cases import transaction_shared_metadata
from transaction_generic_cases import transaction_generic_commands
from transaction_generic_edge_cases import transaction_generic_edges
from transaction_generic_wire_cases import transaction_generic_wire
from connection_diagnostic_cases import connection_diagnostics
from connection_diagnostic_wire_cases import connection_diagnostic_wire
from connection_diagnostic_session_cases import connection_diagnostic_sessions, connection_diagnostic_driver
from whatsmyuri_cases import whatsmyuri_cases, whatsmyuri_wire, whatsmyuri_sessions
from list_commands_cases import list_commands_sessions
from operation_validation_cases import operation_validation
from operation_runtime_cases import operation_cancellation, operation_pipeline
from operation_cursor_cases import operation_cursor_activity, operation_deadlines, operation_truncation
from functools import partial


def session_cache_suite(binary, mongod, results, client, process, wait_ready):
    cases = [
        ('startup', [], [session_startup]),
        ('timeout2', ['localLogicalSessionTimeoutMinutes=2'], [partial(session_startup, timeout=2)]),
        ('timeout0', ['localLogicalSessionTimeoutMinutes=0'], [partial(session_startup, timeout=0)]),
        ('manual', ['enableTestCommands=true', 'disableLogicalSessionCacheRefresh=true'],
         [partial(session_startup, disabled=True), session_lifecycle_commands, session_cache_lifecycle, session_activity,
          plan_cache_session_activity,
          session_kill_commands, session_kill_cursors, session_kill_persistence,
          session_interrupt_operations, session_interrupt_cursors, session_refresh_concurrency,
          session_write_concurrency, session_driver, transaction_commands, transaction_raw_commands,
          transaction_session_effects, transaction_driver, transaction_shared_metadata,
          transaction_generic_commands, transaction_generic_edges, transaction_generic_wire,
          connection_diagnostics, connection_diagnostic_wire, connection_diagnostic_sessions,
          connection_diagnostic_driver, whatsmyuri_cases, whatsmyuri_wire, whatsmyuri_sessions,
          list_commands_sessions,
          operation_validation, operation_cancellation, operation_pipeline,
          operation_cursor_activity, operation_deadlines, operation_truncation,
          session_listing_cases, session_listing_lifecycle]),
        ('background', ['logicalSessionRefreshMillis=200'], [session_startup, session_background]),
        ('capacity', ['enableTestCommands=true', 'disableLogicalSessionCacheRefresh=true', 'maxSessions=2'],
         [partial(session_startup, disabled=True), session_capacity]),
    ]
    count = 0
    for name, settings, checks in cases:
        flags = [value for setting in settings for value in ['--setParameter', setting]]
        with tempfile.TemporaryDirectory(prefix='mongodb-sessions-') as temporary:
            data = Path(temporary); (data/'reference').mkdir()
            with socket.socket() as reservation:
                reservation.bind(('127.0.0.1', 0)); port = reservation.getsockname()[1]
            with (results/f'session-{name}-reference.log').open('w') as reference_log, (results/f'session-{name}-mako.log').open('w') as mako_log:
                with process([str(mongod), '--dbpath', str(data/'reference'), '--port', str(port), '--bind_ip', '127.0.0.1', '--nounixsocket', *flags], stdout=reference_log, stderr=subprocess.STDOUT) as reference:
                    with process([str(binary), '--dbpath', str(data/'mako'), '--bind', '127.0.0.1:0', *flags], stdout=subprocess.PIPE, stderr=mako_log, text=True) as mako:
                        line = mako.stdout.readline().strip()
                        if not line.startswith('MAKO_MONGODB_LISTEN='):
                            raise RuntimeError(f'unexpected server output: {line}')
                        addresses = [line.split('=', 1)[1], f'127.0.0.1:{port}']
                        wait_ready(addresses[0], mako); wait_ready(addresses[1], reference)
                        for check in checks:
                            count += check(addresses, client)
    return count
