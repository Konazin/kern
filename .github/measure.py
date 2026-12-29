"""run.py KERN LABEL REPS CASE... : cada tentativa vira uma linha em LABEL.jsonl e o passo a passo em LABEL.log"""
import json,subprocess,sys,tempfile,time
from pathlib import Path
sys.path.insert(0,"bench")
from hard_cases import hard_case_specs
from bench import TEST_COMMAND
kern,label,reps,*names=sys.argv[1:]
port="8090"
if "@" in label: label,port=label.split("@")
cases={c["id"]:c for c in hard_case_specs()}
for r in range(int(reps)):
    for n in names:
        c=cases["h_"+n]
        with tempfile.TemporaryDirectory(prefix="kb_") as f:
            root=Path(f); c["prepare"](root); task=c["prompts"][(int(__import__("os").environ.get("FIRST","0"))+r)%len(c["prompts"])]
            cmd=[kern,"-C",f,"--url","http://127.0.0.1:"+port,"run","--json","--write","-m",task,"--allow-command",c.get("allowed_command") or TEST_COMMAND]
            for w in c.get("writable_paths") or ("<nenhum>",): cmd+=["--only",w]
            t=time.monotonic()
            try:
                d=subprocess.run(cmd,capture_output=True,text=True,timeout=600); rep=json.loads(d.stdout); err=d.stderr
            except subprocess.TimeoutExpired as e: rep={"answer":"","outcome":"timeout"}; err=(e.stderr or b"").decode()
            except ValueError: rep={"answer":"","outcome":"error"}; err=d.stderr
            try: ok=bool(c["verify"]({"root":root,"answer":rep["answer"]}))
            except Exception: ok=False
            s=rep.get("stats",{})
            row=dict(case=n,rep=r,passed=ok and rep["outcome"]=="ok",files_ok=ok,outcome=rep["outcome"],stop=rep.get("stop"),s=round(time.monotonic()-t),calls=s.get("tool_calls"),ptok=s.get("prompt_tokens"),ctok=s.get("completion_tokens"),answer=rep["answer"])
            open(f"{label}.jsonl","a").write(json.dumps(row,ensure_ascii=False)+"\n")
            open(f"{label}.log","a").write(f"##### {n} {r}\n{err}\n")
            row.pop("answer"); print(row,flush=True)
