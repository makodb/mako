"""Captured validation replies replayed through real OP_MSG sockets."""
from pathlib import Path
from transaction_command_raw_cases import wire_command


def observe(rows, reference): pass


def operation_validation(addresses, client):
    fixture_root = Path(__file__).resolve().parents[2]/'crates/mako-mongodb/tests/fixtures'
    cases = []
    for name in ['operation_diagnostics.tsv', 'operation_stage.tsv']:
        for index, line in enumerate((fixture_root/name).read_text().splitlines()):
            if line.startswith('#'): continue
            command, reply = line.split('\t')
            cases.append(([name,index], bytes.fromhex(command), reply))
    for reference, address in [(True,addresses[1]),(False,addresses[0])]:
        captures=[]
        try:
            for label, command, expected in cases:
                reply=wire_command(address,command).hex()
                captures.append({'case':label,'command':command.hex(),'reply':reply})
                assert reply==expected,(label,reply,expected)
        finally:
            observe(captures,reference)
    return len(cases)
