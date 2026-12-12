from pathlib import Path
import os,subprocess,sys
env=dict(os.environ);env['PATH']='C:/Users/Admin/.cargo/bin;'+env.get('PATH','')
if '--record-ui-errors' in sys.argv:
 env['TRYBUILD']='overwrite';sys.argv.remove('--record-ui-errors')
result=subprocess.run(['C:/Users/Admin/.cargo/bin/cargo.exe']+sys.argv[1:],cwd=Path(__file__).resolve().parents[1],env=env)
raise SystemExit(result.returncode)
