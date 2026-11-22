# 首次候选的授权发布记录

用户2026-11-22明确授权将本轮候选按合适逻辑拆分commit，推送指定比赛仓库并尝试官网评测。仅本仓库配置提交身份与origin，未写全局Git配置；保留原5个commit，不推送其他分支/标签，不重写历史。GitLab只存代码，提交入口在course.educg.net，二者不混淆。

逻辑拆分：5f4241e为离线依赖/精确恢复/许可及构建闭包；d3949d2为内核集成、用户探针源码与设计/调试/AI/来源。第三组为测试/回归/服务器与独立候选验证、README和阶段交付材料。前两组已核对实际索引blob，749和102个精确路径；vendor/备份保持原字节，其他文本仅规范LF，不用git add .。全部中间commit未另跑独立回归，正文明确验证来自最终组合dirty快照，不能伪造逐阶段测试历史。

同服务器确认：只读解析用户指定Xshell学校服务器会话与当前SSH解析后的hostname相同，结果仅保留bool，不公开连接参数，不导入或更改凭据。继续原8CPU/16GiB、固定20260510已核对镜像digest、非特权/无网络容器；oscomp.md旧20250214/20250226只是2025示例，不替换当前固定镜像。镜像config/manifest对应关系见evaluation-environment.md。

用户截图仍使用smp占位符，旧oscomp.md示例RV为2、LA为1，不作为本届参数事实。新增仅用于运行器的QEMU_SMP（默认1，1..8校验）并在固定镜像尝试RV smp2/2GiB真实原盘回归，目的是验证未启动其他hart时是否可运行，不宣称多核调度、并发地址空间安全或平台实际SMP。run.e80629b3（基线d3949d2、dirty归档5fad03440f48b761c8cec8d7f08a5728e0d5b43680cb02009c038eb77e389634）实际QEMU命令为-m 2G -smp 2，固件报告HART Count2、Boot HART0；66真实程序结束，raw未改、资源全部平衡、两组各19 passed/12 failed/1 fault（匹配原tag判定adjudication-24b69e15）。task/fetch0、checker保留失败退出1。RV ELF SHA5b140056cab5ed2171aff04fc29ee9ae48e93315701bc247ed609f7202b712e5与旧smp1原盘相同；这是一轮双hart配置下的单hart内核运行证据，不是SMP能力。

官网操作限制：tabbit CLI注册失效；in-app浏览器导航曾超时。Windows浏览器控制随后因无法可靠确定当前URL被工具终止，未继续输入/点击，也未提交评测。用户提供实际评测链接后仍保留该限制，不借助抓取cookie、浏览器配置或未授权接口绕过。推送完成和官网已评测必须分开报告。

完整发布核对在忽略logs/publication.*中记录原候选清单、实际各组路径、blob摘要、提交正文、最终HEAD与远端响应。源码/二进制/原始日志/私有信息边界和能力限制见submission-readiness.md。后续新功能不继承本次Git提交授权。


Git只读远端确认空仓库；推送dry-run在关闭交互时因没有该GitLab账号可用凭据失败，未发生推送，后续走用户手动完成的标准Git认证，不采集聊天密码或从浏览器提取凭据。实际最终状态以Git响应及远端ref核对为准。
