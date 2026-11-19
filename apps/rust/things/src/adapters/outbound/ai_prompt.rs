//! Shared output contract for AI explanation prompts: Markdown body plus
//! optional safe SVG diagrams. The browser validates every diagram before it
//! replaces the code block with an image.

pub(crate) const AI_REVIEW_ENVELOPE: &str =
    "输出格式：直接输出 Markdown 正文，不要用 JSON 包装或用代码围栏包裹全文。\n";

/// Shared guidance for uploaded photos. AI practice previously omitted this,
/// so the agent never knew the local OCR script was available for handwriting.
pub(crate) const AI_OCR_INSTRUCTIONS: &str = concat!(
    "【用户上传图片】\n",
    "若本次消息附带图片，先直接查看原图；遇到数字、符号、分数线、上下标、手写或印刷模糊时，按需读取 .agents/skills/hyz-image-ocr/SKILL.md 并调用本地 OCR 辅助核对。\n",
    "遇到多栏或双栏排版、多题混排、题干与选项交错、阅读顺序异常时，先调用 OCR 获取 blocks，再结合原图、坐标和文字语义判断阅读顺序。\n",
    "OCR 只是辅助证据，必须回到原图核对；OCR 与原图冲突时以原图为准，无法确认处明确标注不确定。\n",
);

/// Give the agent the server-generated temporary paths so the OCR script can
/// be invoked without guessing a filename. The paths are already validated.
pub(crate) fn image_path_section(images: &[String]) -> String {
    if images.is_empty() {
        return String::new();
    }
    let mut section = String::from("\n【本次临时图片路径（仅用于 hyz-image-ocr）】\n");
    for path in images {
        section.push_str("- ");
        section.push_str(path);
        section.push('\n');
    }
    section.push_str("需要 OCR 时把对应路径直接传给固定脚本；不要读取其他目录。\n");
    section
}

pub(crate) const AI_SVG_INSTRUCTIONS: &str = concat!(
    "当图形有助理解时，用独立的 ```svg 代码块绘制线段图、数轴、对比图或流程图；\n",
    "图形应简洁并有中文文字标注。根元素示例：<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 600 240\">。\n",
    "可使用渐变、样式、变换、滤镜及 #id 内部引用，保持 SVG 结构简洁。\n",
    "禁止脚本、事件处理器、foreignObject、外部资源和外部引用；每图最多 256 个元素、源码不超过 32768 字符。\n",
    "图形显示在白色背景上，请使用深色文字和线条。无需画图时直接使用文字、表格或公式，不必强制绘图。\n",
);
