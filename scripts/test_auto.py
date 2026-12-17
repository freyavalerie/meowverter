"""Integration check for the Linux worker. Uses only synthetic media and isolated state."""
from pathlib import Path
import tempfile, json, os, subprocess, sys, time
exe=Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as td:
    root=Path(td)
    src=root/'source'
    dest=root/'dest'
    state=root/'state'
    for folder in [src,dest,state]: folder.mkdir()
    env=dict(os.environ,MEOWVERTER_AUTO_DIR=str(state),MEOWVERTER_AUTO_DRY_RUN='1',XDG_DATA_HOME=str(root/'data'),HOME=td)
    config=dict(source=str(src),dest=str(dest),format="mp4_h264",quality="small",min_size_mb=0,max_ratio=0.99,pause_while_gaming=False)
    def run(expected=0):
        (state/'config.json').write_text(json.dumps(config))
        result=subprocess.run([exe,'--auto-convert'],env=env,capture_output=True,text=True,timeout=45)
        assert result.returncode==expected,(result.returncode,result.stderr)
        return json.loads((state/'status.json').read_text())
    def clip(path,pattern):
        subprocess.run(['ffmpeg','-loglevel','error','-f','lavfi','-i',pattern+':s=320x240:r=30:d=2','-f','lavfi','-i','sine=frequency=450:d=2','-map','0:v','-map','1:a','-map','1:a','-c:v','libx264','-preset','ultrafast','-crf','0','-c:a','aac',path],check=True)
    file=src/'sample.mp4'
    other=dest/'sample_Meowverter.mp4'
    clip(file,'testsrc2=duration=2')
    clip(other,'color=red')
    sentinel=dest/'.meowverter-auto-tmp'/'keep.txt'
    sentinel.parent.mkdir()
    sentinel.write_text('leave me alone')
    before=file.read_bytes(),other.read_bytes()
    status=run()
    output=dest/'sample_Meowverter_2.mp4'
    assert status['done']==1 and status['failed']==0 and output.exists(),status
    assert (file.read_bytes(),other.read_bytes())==before
    assert sentinel.read_text()=='leave me alone'
    assert subprocess.check_output(['ffprobe','-v','error','-select_streams','a','-show_entries','stream=index','-of','csv=p=0',output]).count(b'\n')==2
    print('PASS: same duration, different file kept, original kept, two audio tracks verified, staging sentinel intact')
    timestamp=output.stat().st_mtime_ns
    status=run()
    assert output.stat().st_mtime_ns==timestamp and len(list(dest.glob('*.mp4')))==2
    print('PASS: restart without re-encoding')
    config.update(max_ratio=0.0001)
    clip(src/'another.mp4','testsrc2=duration=2')
    assert run()['remaining']==0 and (src/'another.mp4').is_file()
    print('PASS: no-gain policy keeps source')
    config.update(dest=str(src))
    assert run(1)['state']=='error'
    print('PASS: refuses identical directories')
