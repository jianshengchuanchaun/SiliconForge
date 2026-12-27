//! Operator-facing entry point. No keys or raw model instructions on the command line.
use serde_json::{Value, json};
use sf_agent::{
    control::{self, Task},
    intent,
};
use sf_ai::connection::LocalServer;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub fn execute(args: &[OsString]) -> Result<Value, String> {
    let cli = std::env::current_exe().map_err(|_| "Missing executable")?;
    match args {
        [op,task] if op=="plan"=>{
            let plan=intent::parse(task.to_str().ok_or("Invalid UTF-8 command")?)?;
            Ok(json!({"plan":plan,"ballot":plan.ballot(),"release_allowed":false}))
        }
        [op,file] if op=="probe"=>control::probe(&cli,Path::new(file)),
        [op,source,out,text,opts @ ..] if op=="run" && opts.len()%2==0=>{
            let text=text.to_str().ok_or("Invalid UTF-8 task")?.to_owned();
            let _=intent::parse(&text)?;
            let (mut reference,mut codex,mut launcher,mut model)=(None,None,None,None);
            for pair in opts.chunks_exact(2){
                let field=match pair[0].to_str(){
                    Some("--codex")=>&mut codex,
                    Some("--reference")=>&mut reference,
                    Some("--qwen-server")=>&mut launcher,
                    Some("--qwen-weights")=>&mut model,
                    _=>return Err("Unknown agent option".into())
                };
                if field.replace(PathBuf::from(&pair[1])).is_some(){return Err("Repeated agent option".into())}
            }
            let server=match (launcher,model){
                (Some(exe),Some(weights))=>Some(LocalServer::start(&exe,&weights,"Qwen3.5-4B")?),
                (None,None)=>None,
                _=>return Err("Specify both --qwen-server and --qwen-weights".into())
            };
            let run=Task{local_decisions:codex.is_some()&&server.is_some(),cli,input:source.into(),out:out.into(),text,codex,qwen:server.as_ref().map(|s|s.endpoint()),api:None,allow_remote_ballot:false,reference};
            run.run(&run.pin()?,|_|true)
        },
        _=>Err("Expected agent plan TASK, agent probe CODEX, or agent run INPUT NEW_DIR TASK [options]".into())
    }
}
