//! Only the managed loopback process may interpret free-form questions.
//! The model has no execution capability, project paths or tool call channel.
use super::*;

fn prompt(scope: &str, text: &str) -> String {
    format!(
        r#"你是 EDA 桌面助手。当前工具为{}。用户若明确要求界面操作，只输出下列一个英文代号，不输出解释。
HOLD 显示保持时间最差路径，SETUP 显示建立时间最差路径，CHECK 对当前RTL做语法检查，SUMMARY 读取当前视图数据，FIT 适配版图，LAYOUT 打开版图，RTL 打开代码编辑器，STA 打开时序分析，VERIFY 打开验证管理器。
只在明确要求上述单个操作时选择代号，涉及参数、否定或多步要求请澄清。知识问题直接简短中文回答。没有设计数据，不能声称执行操作、报告结果、运行程序或签核。用户输入为以下JSON字符串
{}"#,
        caption(scope),
        serde_json::Value::String(text.to_owned())
    )
}

impl Studio {
    pub(super) fn ask_local(&mut self, ctx: &Context, scope: &'static str, q: &str) -> Answer {
        let endpoint = self
            .tasks
            .chat_model()
            .filter(|e| e.is_local())
            .ok_or("请先连接 Studio 托管的本地模型。")?;
        if self.tasks.busy() {
            return Err("本地模型或流程正在运行，请稍后再试。".into());
        }
        if self.chat.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return Err("上一次本机推理尚未结束。可以先使用本地指令。".into());
        }
        let prompt = prompt(scope, q);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("studio-dialog".into())
            .spawn(move || {
                let result = endpoint
                    .ask(&prompt)
                    .map_err(|_| "本机模型未能应答，请检查连接。".into());
                let _ = tx.send(result);
                ctx.request_repaint();
            })
            .map_err(|_| "无法启动本地推理线程")?;
        self.chat.worker = Some(worker);
        if let Some(t) = self.chat.history.last_mut() {
            t.model = true
        }
        self.chat.pending = Some(Pending::Model(scope, self.tasks.chat_generation(), rx));
        Ok(String::new())
    }
    pub(super) fn model_reply(&mut self, text: &str) -> Answer {
        let s = text.trim();
        let req = match s {
            "HOLD" | "SETUP" => R::Timing {
                hold: Some(s == "HOLD"),
                post: None,
                temp: None,
            },
            "CHECK" => R::Check,
            "SUMMARY" => R::Summary,
            "FIT" => R::Fit,
            "LAYOUT" => R::Open("layout"),
            "RTL" => R::Open("rtl"),
            "STA" => R::Open("timing"),
            "VERIFY" => R::Open("verify"),
            "" => return Err("本机模型返回空内容，未执行操作。".into()),
            _ => {
                return Ok(format!(
                    "模型答复 · 未调用工具\n{}",
                    s.chars().take(2200).collect::<String>()
                ));
            }
        };
        let turn = self
            .chat
            .history
            .last()
            .filter(|turn| turn.model && turn.result.is_none() && turn.source == self.scope())
            .ok_or("原问题已结束或页面已切换。未调用工具。")?;
        if !dialog::confirms_model_action(&turn.question, &req) {
            return Err(format!(
                "模型建议与原问题无法核对，未调用工具。请单独说明操作和目标，例如「{}」。",
                examples(self.scope())[0]
            ));
        }
        self.perform(req)
    }
}
