use meta_agent_policy::{evaluate_crate_policy, evaluate_diff, exit_code, DiffInput};
use meta_agent_report::{CompressorConfig, ContextCompressor, PrReporter, ReportInput};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

#[derive(Default)]
struct Options {
    adapter: String, prompt: String, tool: String, arguments: String,
    base: String, head: String, patch_file: String, command: String,
    format: String, max_markdown_bytes: usize, max_ndjson_bytes: usize, rest: Vec<String>,
}

fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index).cloned().ok_or_else(|| format!("missing value for {flag}"))
}
fn parse(args: &[String]) -> Result<Options, String> {
    let mut out = Options { adapter:"cli".into(), base:"origin/main".into(), head:"HEAD".into(),
        format:"ndjson".into(), max_markdown_bytes:4096, max_ndjson_bytes:1_048_576, ..Options::default() };
    let mut i=0;
    while i<args.len() {
        match args[i].as_str() {
            "--" => { out.rest.extend_from_slice(&args[i+1..]); break; }
            "--adapter" => out.adapter=value(args,&mut i,"--adapter")?,
            "--prompt" => out.prompt=value(args,&mut i,"--prompt")?,
            "--tool" => out.tool=value(args,&mut i,"--tool")?,
            "--arguments" => out.arguments=value(args,&mut i,"--arguments")?,
            "--base" => out.base=value(args,&mut i,"--base")?,
            "--head" => out.head=value(args,&mut i,"--head")?,
            "--patch-file" => out.patch_file=value(args,&mut i,"--patch-file")?,
            "--command" => out.command=value(args,&mut i,"--command")?,
            "--format" => out.format=value(args,&mut i,"--format")?,
            "--max-markdown-bytes" => out.max_markdown_bytes=value(args,&mut i,"--max-markdown-bytes")?.parse().map_err(|_|"invalid markdown byte limit")?,
            "--max-ndjson-bytes" => out.max_ndjson_bytes=value(args,&mut i,"--max-ndjson-bytes")?.parse().map_err(|_|"invalid NDJSON byte limit")?,
            flag => return Err(format!("unknown option: {flag}")),
        }
        i+=1;
    }
    if out.format!="ndjson" && out.format!="markdown" { return Err("--format must be ndjson or markdown".into()); }
    Ok(out)
}
fn read_stdin() -> Result<String,String> {
    let mut input=String::new();
    io::stdin().read_to_string(&mut input).map_err(|e|format!("stdin: {e}"))?;
    Ok(input)
}
fn configured_adapter(name:&str)->Result<(String,Vec<String>),String> {
    let config=fs::read_to_string("meta-agent.toml").map_err(|e|format!("read meta-agent.toml: {e}"))?;
    let section=format!("[adapters.{name}]");
    let mut active=false; let mut program=None; let mut args=Vec::new();
    for raw in config.lines() {
        let line=raw.trim();
        if line.starts_with('[') { active=line==section; continue; }
        if !active || line.is_empty() || line.starts_with('#') { continue; }
        if let Some((key,value))=line.split_once('=') {
            match key.trim() {
                "program" => program=Some(value.trim().trim_matches('"').to_owned()),
                "args" => {
                    let body=value.trim().trim_start_matches('[').trim_end_matches(']');
                    args=body.split(',').map(str::trim).filter(|v|!v.is_empty())
                        .map(|v|v.trim_matches('"').to_owned()).collect();
                }
                _=>{}
            }
        }
    }
    Ok((program.filter(|v|!v.is_empty()).ok_or_else(||format!("missing {section}.program"))?,args))
}
fn execute(program:&str,args:&[String],input:Option<&str>)->Result<i32,String> {
    let mut child=Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e|format!("cannot start {program}: {e}"))?;
    if let Some(data)=input {
        if let Some(mut stdin)=child.stdin.take() { stdin.write_all(data.as_bytes()).map_err(|e|format!("stdin write: {e}"))?; }
    }
    let output=child.wait_with_output().map_err(|e|format!("wait for {program}: {e}"))?;
    io::stdout().write_all(&output.stdout).map_err(|e|format!("stdout: {e}"))?;
    io::stderr().write_all(&output.stderr).map_err(|e|format!("stderr: {e}"))?;
    Ok(output.status.code().unwrap_or(2).clamp(0,255))
}
fn mcp_call(options:&Options)->Result<i32,String> {
    if options.tool.is_empty() { return Err("MCP requires --tool".into()); }
    let (program,server_args)=if options.command.is_empty(){configured_adapter("mcp")?}else{(options.command.clone(),options.rest.clone())};
    let arguments:Value=if options.arguments.is_empty(){json!({})}else{serde_json::from_str(&options.arguments).map_err(|e|format!("invalid --arguments JSON: {e}"))?};
    let mut child=Command::new(&program).args(&server_args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
        .spawn().map_err(|e|format!("cannot start MCP server: {e}"))?;
    let mut input=child.stdin.take().ok_or("MCP stdin unavailable")?;
    let output=child.stdout.take().ok_or("MCP stdout unavailable")?;
    let mut reader=io::BufReader::new(output);
    let init=json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"meta-agent","version":env!("CARGO_PKG_VERSION")}}});
    writeln!(input,"{init}").map_err(|e|format!("MCP initialize: {e}"))?;
    let mut response=String::new();
    reader.read_line(&mut response).map_err(|e|format!("MCP initialize response: {e}"))?;
    let parsed:Value=serde_json::from_str(&response).map_err(|e|format!("invalid MCP initialize response: {e}"))?;
    if parsed.get("error").is_some() { return Err(format!("MCP initialize rejected: {parsed}")); }
    writeln!(input,"{}",json!({"jsonrpc":"2.0","method":"notifications/initialized"})).map_err(|e|format!("MCP initialized notification: {e}"))?;
    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":options.tool,"arguments":arguments}}))
        .map_err(|e|format!("MCP tools/call: {e}"))?;
    input.flush().map_err(|e|format!("MCP flush: {e}"))?;
    let mut result=String::new();
    reader.read_line(&mut result).map_err(|e|format!("MCP tool response: {e}"))?;
    println!("{}",result.trim_end());
    drop(input);
    let status=child.wait().map_err(|e|format!("MCP server wait: {e}"))?;
    if !status.success() { return Ok(status.code().unwrap_or(2).clamp(0,255)); }
    let value:Value=serde_json::from_str(&result).map_err(|e|format!("invalid MCP tool response: {e}"))?;
    Ok(if value.get("error").is_some() || value.pointer("/result/isError")==Some(&Value::Bool(true)){1}else{0})
}
fn run_adapter(options:&Options)->Result<i32,String> {
    if options.adapter=="mcp" { return mcp_call(options); }
    if options.adapter!="cli" && options.prompt.trim().is_empty() { return Err("--prompt is required".into()); }
    let (program,mut args)=if options.command.is_empty(){configured_adapter(&options.adapter)?}else{(options.command.clone(),options.rest.clone())};
    if options.adapter=="cli" { return execute(&program,&args,None); }
    args.push(options.prompt.clone());
    execute(&program,&args,None)
}
fn gate(options:&Options)->Result<i32,String> {
    if options.format!="ndjson" { return Err("ci-gate currently supports --format ndjson only".into()); }
    let patch=if options.patch_file.is_empty() {
        let range=format!("{}..{}",options.base,options.head);
        let output=Command::new("git").args(["diff","--no-ext-diff","--unified=0",&range]).output().map_err(|e|format!("git diff: {e}"))?;
        if !output.status.success(){return Err(String::from_utf8_lossy(&output.stderr).into_owned());}
        String::from_utf8(output.stdout).map_err(|e|format!("git diff is not UTF-8: {e}"))?
    } else { fs::read_to_string(&options.patch_file).map_err(|e|format!("read patch: {e}"))? };
    let findings=evaluate_diff(&DiffInput{patch:&patch,max_added_lines:2000,max_files:20,max_ms:250}).map_err(|e|e.to_string())?;
    let mut all=findings;
    all.extend(evaluate_crate_policy(Path::new("Cargo.toml"),Path::new("Cargo.lock")).map_err(|e|e.to_string())?);
    for finding in &all { println!("{}",finding.to_ndjson()); }
    Ok(exit_code(&all,false))
}
fn compact(options:&Options)->Result<i32,String> {
    let input=read_stdin()?;
    let compressor=ContextCompressor::new(CompressorConfig{max_markdown_bytes:options.max_markdown_bytes,max_ndjson_bytes:options.max_ndjson_bytes});
    let result=compressor.compress(&input,&[]);
    println!("{}",result.text);
    Ok(0)
}
fn wrap(options:&Options)->Result<i32,String> {
    if options.rest.is_empty(){return Err("wrap requires a command after --".into());}
    let output=Command::new(&options.rest[0]).args(&options.rest[1..]).output().map_err(|e|format!("cannot start wrapped command: {e}"))?;
    let stdout=String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr=String::from_utf8_lossy(&output.stderr).into_owned();
    let report=PrReporter::default().report(&ReportInput{stdout:&stdout,stderr:&stderr,cargo_diagnostics:"",diff_stats:"",findings_ndjson:"",unchanged_context:&[]});
    print!("{}",report.markdown);
    io::stderr().write_all(&output.stderr).map_err(|e|format!("stderr: {e}"))?;
    Ok(output.status.code().unwrap_or(2).clamp(0,255))
}
fn dispatch(command:&str,options:&Options)->Result<i32,String>{
    match command{"run"=>run_adapter(options),"wrap"=>wrap(options),"audit"|"ci-gate"=>gate(options),"compact"=>compact(options),
        _=>Err(format!("unknown command: {command}; expected run, wrap, audit, compact, ci-gate"))}
}
fn main()->ExitCode {
    let mut args=env::args().skip(1);
    let Some(command)=args.next() else {eprintln!("usage: meta-agent <run|wrap|audit|compact|ci-gate> [options]");return ExitCode::from(2)};
    let rest:Vec<String>=args.collect();
    match parse(&rest).and_then(|options|dispatch(&command,&options)){
        Ok(code)=>ExitCode::from(code as u8),
        Err(error)=>{eprintln!("{error}");ExitCode::from(2)}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn codex_and_claude_are_configured_adapters(){
        assert_eq!(configured_adapter("codex").map(|v|v.0).as_deref(),Ok("codex"));
        assert_eq!(configured_adapter("claude").map(|v|v.0).as_deref(),Ok("claude"));
    }
    #[test] fn invalid_adapter_is_an_error(){
        let options=Options{adapter:"missing".into(),prompt:"task".into(),..Options::default()};
        assert!(run_adapter(&options).is_err());
    }
    #[test] fn simulated_gate_codes_are_zero_one_two(){
        let pass="diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn safe() {}\n";
        let fail="diff --git a/src/a.rs b/src/a.rs\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+std::mem::uninitialized();\n";
        let good=evaluate_diff(&DiffInput{patch:pass,max_added_lines:2000,max_files:20,max_ms:250});
        let bad=evaluate_diff(&DiffInput{patch:fail,max_added_lines:2000,max_files:20,max_ms:250});
        assert!(matches!(good,Ok(ref findings) if exit_code(findings,false)==0));
        assert!(matches!(bad,Ok(ref findings) if exit_code(findings,false)==1));
        assert_eq!(exit_code(&[],true),2);
    }
}
