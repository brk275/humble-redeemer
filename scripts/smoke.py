#!/usr/bin/env python3
"""Offline native-worker, CLI and MCP integration checks. Never signs in."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import queue
import threading
import time


class SettledTemporaryDirectory(tempfile.TemporaryDirectory):
    def cleanup(self):
        # Windows releases process/database handles asynchronously after quit.
        for attempt in range(40):
            try:
                super().cleanup()
                return
            except PermissionError:
                if attempt == 39:
                    raise
                time.sleep(0.25)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", default="target/debug")
    args = parser.parse_args()
    folder = Path(args.bin_dir).resolve()
    executable = folder / ("hrctl.exe" if os.name == "nt" else "hrctl")
    with SettledTemporaryDirectory(prefix="hr-synthetic-") as data:
        env = {**os.environ, "HUMBLE_REDEEMER_DATA_DIR": data, "HUMBLE_REDEEMER_TRACE": "1"}
        def run_cli(arguments, timeout=60):
            # Disk-backed capture avoids inherited Windows pipe handles keeping
            # communicate() alive after a timed-out child has been killed.
            with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
                child = subprocess.Popen([str(executable), "--demo", "--json", *arguments], env=env, stdout=output, stderr=errors)
                try: code = child.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    child.kill(); child.wait(timeout=10)
                    trace = Path(data) / 'worker-trace.log'
                    if trace.exists(): print(trace.read_text()[-8000:], flush=True)
                    raise RuntimeError('CLI timed out: ' + arguments[0])
                output.seek(0); errors.seek(0)
                result = output.read().decode(); error = errors.read().decode()
                return code, result, error
        def cli(*arguments):
            print("Checking CLI " + arguments[0], flush=True)
            code, result, error = run_cli(arguments)
            if code: raise RuntimeError('CLI failed: ' + error)
            return json.loads(result)
        mcp = None
        try:
            print('Checking auto-start CLI with redirected stdout', flush=True)
            first = subprocess.Popen([str(executable), '--demo', '--json', 'status'], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            first_output = queue.Queue()
            threading.Thread(target=lambda: first_output.put(first.stdout.read()), daemon=True).start()
            try:
                first.wait(timeout=30)
                state = json.loads(first_output.get(timeout=5))
                assert first.returncode == 0
            except (subprocess.TimeoutExpired, queue.Empty):
                if first.poll() is None: first.kill(); first.wait(timeout=10)
                raise RuntimeError('CLI auto-start retained a host pipe or failed to exit')
            assert state["demo"] and state["humble"]["connected"]
            claimed = cli('library', '--choice-only', '--eligible-only')
            assert {g['id'] for g in claimed['games']} == {'demo-0','demo-1'}
            assert {g['outcome'] for g in claimed['games']} == {'ready','unrevealed'}
            plan = cli("plan", "--games", "demo-0")
            denied, _, _ = run_cli(['batch', 'start', plan['id']], timeout=30)
            assert denied != 0
            cli("batch", "approve", plan["id"], "--digest", plan["digest"])
            cli("batch", "start", plan["id"])
            for _ in range(12):
                state = cli("status")
                if next(b for b in state["batches"] if b["id"] == plan["id"])["state"] == "complete":
                    break
                time.sleep(1)
            assert next(b for b in state["batches"] if b["id"] == plan["id"])["state"] == "complete"
            report = Path(data) / "report.csv"
            cli("export", str(report))
            assert "product_key" not in report.read_text()
            mcp = subprocess.Popen([str(executable), "--demo", "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8")
            incoming = queue.Queue()
            def read_protocol():
                for line in mcp.stdout:
                    incoming.put(line)
                incoming.put(None)
            threading.Thread(target=read_protocol, daemon=True).start()
            def rpc(message):
                print("Checking MCP " + message["method"], flush=True)
                mcp.stdin.write(json.dumps(message) + "\n")
                mcp.stdin.flush()
                if "id" in message:
                    try:
                        line = incoming.get(timeout=25)
                    except queue.Empty:
                        raise RuntimeError("MCP response timed out for " + message["method"])
                    if line is None: raise RuntimeError("MCP process exited before a response")
                    return json.loads(line)
            init = rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "synthetic-smoke", "version": "1"}}})
            assert "result" in init
            rpc({"jsonrpc": "2.0", "method": "notifications/initialized"})
            tools = rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
            names = {t["name"] for t in tools["result"]["tools"]}
            assert {"status", "ownership", "plan_batch", "approve_batch", "control_batch"} <= names
            assert not any("password" in name or "reveal_key" in name for name in names)
            status = rpc({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "status", "arguments": {}}})
            payload = json.loads(status["result"]["content"][0]["text"])
            assert payload["demo"] and len(payload["games"]) == len(state["games"])
            claimed_rpc = rpc({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"library","arguments":{"choice_only":True,"eligible_only":True}}})
            claimed_mcp = json.loads(claimed_rpc['result']['content'][0]['text'])
            claimed_cli = cli('library', '--choice-only', '--eligible-only')
            assert claimed_mcp == claimed_cli
            assert {g['id'] for g in claimed_mcp['games']} == {'demo-1'}
            ownership_rpc = rpc({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ownership","arguments":{"app_ids":[101,100,100]}}})
            ownership_mcp = json.loads(ownership_rpc['result']['content'][0]['text'])
            ownership_cli = cli('ownership', '--apps', '100,101')
            assert ownership_mcp['apps'] == ownership_cli['apps']
            assert [app['app_id'] for app in ownership_mcp['apps']] == [100,101]
            assert {'psn_offers','psn_report','psn_plan','psn_open','psn_refresh'} <= names
            assert not any(n.startswith('psn_') and any(word in n for word in ('confirm','session','checkout','owned')) for n in names)
            psn_rpc = rpc({'jsonrpc':'2.0','id':6,'method':'tools/call','params':{'name':'psn_offers','arguments':{}}})
            psn_mcp = json.loads(psn_rpc['result']['content'][0]['text'])
            psn_cli = cli('psn','offers')
            assert psn_cli == psn_mcp and len(psn_cli['offers']) == 8 and not psn_cli['history']
            prefs = cli('psn','preferences','--categories','monthly,free_to_play','--exclude','psn-demo-2')
            assert not prefs['history'] and not prefs['checklists'] and prefs['open_request'] is None
            prefs_rpc = rpc({'jsonrpc':'2.0','id':60,'method':'tools/call','params':{'name':'psn_preferences','arguments':{'categories':['monthly','free_to_play'],'excluded_offers':['psn-demo-2']}}})
            assert json.loads(prefs_rpc['result']['content'][0]['text']) == prefs
            matching_rpc = rpc({'jsonrpc':'2.0','id':61,'method':'tools/call','params':{'name':'psn_matching','arguments':{}}})
            assert json.loads(matching_rpc['result']['content'][0]['text']) == cli('psn','matching')
            assert cli('psn','matching')['offer_ids'] == ['psn-demo-0']
            planned_psn = cli('psn','plan','--offers','psn-demo-0')
            checklist = planned_psn['checklists'][-1]
            opened_psn = cli('psn','open',checklist['id'],'psn-demo-0')
            assert opened_psn['open_request'] and not opened_psn['history']
            denied, _, _ = run_cli(['psn','confirm','claimed'])
            assert denied != 0
            forbidden = rpc({'jsonrpc':'2.0','id':7,'method':'tools/call','params':{'name':'psn_confirm','arguments':{'outcome':'claimed'}}})
            assert 'error' in forbidden or forbidden.get('result',{}).get('isError')
            observed_rpc = rpc({'jsonrpc':'2.0','id':8,'method':'tools/call','params':{'name':'psn_record_observations','arguments':{'checklist_id':checklist['id'],'observations':[{'offer_id':'psn-demo-0','outcome':'claimed'}]}}})
            observed_mcp = json.loads(observed_rpc['result']['content'][0]['text'])
            observed_cli = cli('psn','report')
            assert observed_mcp == observed_cli
            assert len(observed_cli['history']) == 1 and observed_cli['history'][0]['recorded_by'] == 'assistant_observed'
            observations = Path(data) / 'observations.json'
            observations.write_text(json.dumps([{'offer_id':'psn-demo-0','outcome':'claimed'}]))
            repeated = cli('psn','record-observations',checklist['id'],str(observations))
            assert len(repeated['history']) == 1
            mcp.stdin.close()
            mcp.wait(timeout=10)
            print("PASS: native IPC, approval gate, queue completion, redacted export, official SDK MCP handshake/tools/status")
        finally:
            if mcp is not None and mcp.poll() is None:
                mcp.terminate()
                try: mcp.wait(timeout=10)
                except subprocess.TimeoutExpired: mcp.kill(); mcp.wait(timeout=10)
            try: run_cli(['quit', '--pause'], timeout=10)
            except RuntimeError: pass
            time.sleep(0.5)


if __name__ == "__main__":
    main()
