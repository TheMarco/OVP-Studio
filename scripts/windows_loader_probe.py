"""Windows QA. Inspect declared imports if the test process cannot load."""
import os, sys, subprocess, shutil, tempfile, zipfile
from pathlib import Path
ROOT = Path(__file__).resolve().parents[1]
system = Path(os.environ['SystemRoot'])
exe = Path(sys.argv[1]).resolve()
def probe(path, env=None):
    result = subprocess.run([path, '--list'], env=env, capture_output=True,timeout=40)
    print(path, 'loader exit', hex(result.returncode & 0xffffffff), flush=True)
    if result.stderr: print(result.stderr[:600],flush=True)
    return result.returncode

def diagnose(path, search):
    import pefile
    from functools import lru_cache
    @lru_cache(None)
    def read(p):
        pe = pefile.PE(str(p),fast_load=True)
        pe.parse_data_directories(directories=[0,1])
        imports={x.dll.decode():[i.name if i.name else i.ordinal for i in x.imports] for x in getattr(pe,'DIRECTORY_ENTRY_IMPORT',[])}
        exports=set()
        if hasattr(pe,'DIRECTORY_ENTRY_EXPORT'):
            for entry in pe.DIRECTORY_ENTRY_EXPORT.symbols:
                exports.add(entry.name)
                exports.add(entry.ordinal)
        pe.close()
        return imports,exports
    print('Direct imports:',list(read(path)[0]),flush=True)
    pending=[path]
    seen=set()
    while pending:
        current=pending.pop()
        if current in seen: continue
        seen.add(current)
        for name,items in read(current)[0].items():
            if name.lower().startswith(('api-ms-','ext-ms-')): continue
            matches=[d/name for d in search if (d/name).is_file()]
            if not matches:
                print('Absent',current.name, name, flush=True)
                continue
            dll=matches[0]
            missing=set(items)-read(dll)[1]
            if missing: print('Missing imports:',current.name,'from',dll, list(missing)[:15], 'other locations:', [str(m) for m in matches[1:]],flush=True)
            if system not in dll.parents: pending.append(dll)
    print('Dependency closure:',len(seen),'application files',flush=True)

old=probe(exe)
if old:
    try:
        diagnose(exe,[exe.parent,system/'System32',system,Path.cwd(),*[Path(s) for s in os.environ['PATH'].split(';') if s]])
        subprocess.run(['powershell.exe','-NoProfile','-Command',"""Get-WinEvent -FilterHashtable @{LogName='System';Id=26;StartTime=(Get-Date).AddMinutes(-3)} -ErrorAction SilentlyContinue | Where-Object Message -Match 'ovp_desktop_lib' | ForEach-Object Message"""], timeout=15)
    except Exception as e:
        print('Import diagnostics:',repr(e),flush=True)
with tempfile.TemporaryDirectory() as temp:
    with zipfile.ZipFile(next((ROOT/'apps/desktop/dist-packages').glob('*.zip'))) as zipf:
        zipf.extractall(temp)
    portable=Path(temp)/'OVP Studio'
    target=Path(shutil.copy2(exe,portable))
    env=dict(os.environ,PATH=os.pathsep.join(str(p) for p in (portable,system/'System32',system)))
    if probe(target,env):
        diagnose(target,[portable,system/'System32',system])
        diagnose(portable/'ovp-desktop.exe',[portable,system/'System32',system])
        raise SystemExit('Could not load packaged test binary')
    print('Testing with the actual packaged runtime',flush=True)
    result=subprocess.run([target,*sys.argv[2:]],env=env)
    raise SystemExit(result.returncode)
