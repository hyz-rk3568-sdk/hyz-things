//! Typed data-analysis question recipes; AI text is untrusted until verified.
use serde::{Deserialize, Serialize};

pub const QUIZ_QUESTIONS: usize = 20;
pub const QUIZ_GROUPS: usize = 4;
pub const QUIZ_PER_GROUP: usize = 5;
pub const QUIZ_SECONDS: u64 = 1200;

// Statistical material topics and representative indicators, separate from question skills.
// Keep labels stable: they are stored in historical papers and used for recent-topic balancing.
pub const TOPICS: [(&str, &str); 19] = [
    ("宏观经济", "GDP、三次产业、经济增长、物价"),
    ("人口与就业", "人口结构、出生人口、就业人数、工资"),
    ("农业农村", "粮食、农作物、畜牧、水产、农业产值"),
    ("工业制造", "工业增加值、工业企业、制造业产量"),
    ("建筑业", "建筑企业、建筑业产值、施工面积"),
    ("能源资源", "煤炭、电力、石油、天然气、能源消费"),
    ("生态环境", "环境治理、碳排放、水资源、污染防治"),
    ("投资房地产", "固定资产投资、房地产开发、商品房销售"),
    ("消费零售", "社会消费品零售、电商、商品销售"),
    ("交通物流", "铁路、公路、航空、货运、客运、快递"),
    ("通信互联网", "电信、互联网用户、软件产业、数字经济"),
    ("对外贸易", "进出口、贸易顺差、外商投资"),
    ("财政金融", "财政收支、税收、银行、贷款、保险"),
    (
        "居民收入与社会保障",
        "人均收入、居民消费、养老保险、社会救助",
    ),
    ("科技创新", "研发投入、科研人员、专利、技术成果"),
    ("教育", "学校数量、招生、在校生、毕业生"),
    ("文化旅游体育", "旅游人次、旅游收入、文化产业、体育产业"),
    ("医疗卫生", "医院、医护人员、医疗机构、诊疗人次"),
    (
        "企业经营与产业发展",
        "企业数量、营业收入、利润、产业化率、新兴产业",
    ),
];

pub fn topic_scope(topic: &str) -> Option<&'static str> {
    TOPICS
        .iter()
        .find_map(|(name, scope)| (*name == topic).then_some(*scope))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Material {
    pub topic: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedCardSnapshot {
    pub front: String,
    pub back: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratedQuestion {
    pub target_id: String,
    pub question: String,
    pub options: [String; 4],
    pub correct_index: usize,
    pub explanation: String,
}

pub struct GeneratedCard {
    pub id: String,
    pub path: String,
    pub hash: String,
    pub skill: String,
    pub source_kind: String,
    pub snapshot: RelatedCardSnapshot,
}

impl GeneratedQuestion {
    pub fn into_verified(self, card: GeneratedCard) -> Result<VerifiedQuestion, &'static str> {
        if self.target_id != card.id {
            return Err("题目卡片与指定目标不一致");
        }
        let answer = self
            .options
            .get(self.correct_index)
            .ok_or("答案下标无效")?
            .clone();
        Ok(VerifiedQuestion {
            question: self.question,
            options: self.options,
            correct_index: self.correct_index,
            answer,
            explanation: self.explanation,
            skill: card.skill,
            evidence: String::new(),
            card_id: Some(card.id),
            card_path: Some(card.path),
            source_kind: Some(card.source_kind),
            source_hash: Some(card.hash),
            related_card: Some(card.snapshot),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifiedQuestion {
    pub question: String,
    pub options: [String; 4],
    pub correct_index: usize,
    pub answer: String,
    pub explanation: String,
    pub skill: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_card: Option<RelatedCardSnapshot>,
}

impl VerifiedQuestion {
    pub fn related_card_for(
        &self,
        card_id: &str,
        current: RelatedCardSnapshot,
    ) -> Option<RelatedCardSnapshot> {
        (self.card_id.as_deref() == Some(card_id)).then_some(current)
    }
}

/// Choose distinct untried topics for a parallel generation wave.
/// Retry identity is the topic itself, not an invented source URL or section.
/// Existing historical material JSON may still include legacy fields: serde
/// ignores them when deserializing the two-field Material above.
pub fn select_material_batch(
    ordered: &[Material],
    completed: &[Material],
    attempted: &std::collections::HashSet<String>,
    limit: usize,
) -> Vec<Material> {
    let mut seen = completed
        .iter()
        .map(|material| material.topic.clone())
        .collect::<std::collections::HashSet<_>>();
    let mut selected = Vec::new();
    for material in ordered {
        if selected.len() == limit {
            break;
        }
        if attempted.contains(&material.topic) || !seen.insert(material.topic.clone()) {
            continue;
        }
        selected.push(material.clone());
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material(topic: &str) -> Material {
        Material {
            topic: topic.to_owned(),
            text: "全年粮食产量71488万吨，比上年增加838万吨，增产1.2%。".into(),
        }
    }

    #[test]
    fn generated_question_accepts_only_content_fields() {
        let question: GeneratedQuestion = serde_json::from_value(serde_json::json!({
            "target_id": "card-1", "question": "去年业务量是多少？", "options": ["1", "2", "3", "4"],
            "correct_index": 1, "explanation": "今年除以增长倍数"
        })).expect("generated questions do not need server-owned metadata");
        assert_eq!(question.options[question.correct_index], "2");
    }

    #[test]
    fn generated_question_uses_selected_card_and_derived_answer() {
        let question: GeneratedQuestion = serde_json::from_value(serde_json::json!({
            "target_id": "card-1", "question": "题干", "options": ["甲", "乙", "丙", "丁"],
            "correct_index": 1, "explanation": "解析"
        }))
        .unwrap();
        let card = GeneratedCard {
            id: "card-1".into(),
            path: "cards.md".into(),
            hash: "hash".into(),
            skill: "增长率".into(),
            source_kind: "wrong".into(),
            snapshot: RelatedCardSnapshot {
                front: "方法".into(),
                back: "步骤".into(),
            },
        };
        let saved = question.into_verified(card).unwrap();
        assert_eq!(saved.answer, "乙");
        assert_eq!(saved.skill, "增长率");
        assert_eq!(saved.source_kind.as_deref(), Some("wrong"));
        assert_eq!(saved.card_id.as_deref(), Some("card-1"));
        assert!(saved.evidence.is_empty());
    }

    #[test]
    fn generated_question_rejects_unplanned_card_and_invalid_answer() {
        let card = || GeneratedCard {
            id: "card-1".into(),
            path: "cards.md".into(),
            hash: "hash".into(),
            skill: "增长率".into(),
            source_kind: "wrong".into(),
            snapshot: RelatedCardSnapshot {
                front: "方法".into(),
                back: "步骤".into(),
            },
        };
        let value = serde_json::json!({
            "target_id": "card-1", "question": "题干", "options": ["甲", "乙", "丙", "丁"],
            "correct_index": 1, "explanation": "解析"
        });
        let mut wrong_card: GeneratedQuestion = serde_json::from_value(value.clone()).unwrap();
        wrong_card.target_id = "other-card".into();
        assert!(wrong_card.into_verified(card()).is_err());
        let mut wrong_answer: GeneratedQuestion = serde_json::from_value(value).unwrap();
        wrong_answer.correct_index = 4;
        assert!(wrong_answer.into_verified(card()).is_err());
    }

    #[test]
    fn related_card_uses_current_content_for_matching_uuid() {
        let question: VerifiedQuestion = serde_json::from_value(serde_json::json!({
            "question":"题目", "options":["1","2","3","4"], "correct_index":0,
            "answer":"1", "explanation":"解析", "skill":"基期量", "evidence":"统计数据",
            "card_id":"card-1", "source_hash":"old", "related_card":{"front":"旧", "back":"旧"}
        }))
        .unwrap();
        let current = RelatedCardSnapshot {
            front: "新".into(),
            back: "新解法".into(),
        };
        assert_eq!(
            question.related_card_for("card-1", current.clone()),
            Some(current.clone())
        );
        assert_eq!(question.related_card_for("another-card", current), None);
    }

    #[test]
    fn saved_question_preserves_its_related_method_card_snapshot() {
        let value = serde_json::json!({
            "question":"上一年的业务量？", "options":["1","2","3","4"],
            "correct_index":0, "answer":"1", "explanation":"解析", "skill":"基期量", "evidence":"统计数据",
            "related_card":{"front":"基期量方法", "back":"$B=A/(1+r)$"}
        });
        let question: VerifiedQuestion = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(question).unwrap()["related_card"],
            value["related_card"]
        );
    }

    #[test]
    fn material_wire_has_only_topic_and_text_and_reads_legacy_history() {
        let material = material("农业");
        let json = serde_json::to_value(&material).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 2);
        assert_eq!(json["topic"], "农业");
        assert_eq!(json["text"], material.text);
        for removed in ["section", "subtopic", "source_url"] {
            assert!(json.get(removed).is_none());
        }
        // Existing SQLite groups_json is never rewritten; archived papers and
        // exact-question retries must continue decoding the old five-field JSON.
        let historic = serde_json::json!({
            "section": "二、农业",
            "topic": "农业",
            "subtopic": "粮食生产",
            "text": "历史材料",
            "source_url": "practice-theme-1"
        });
        let restored: Material = serde_json::from_value(historic).unwrap();
        assert_eq!(
            restored,
            Material {
                topic: "农业".into(),
                text: "历史材料".into()
            }
        );
        assert_eq!(
            serde_json::to_value(&restored)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn waves_select_distinct_topics_without_source_or_section() {
        let ordered = ["农业", "工业能源", "工业能源", "国内消费", "宏观经济"]
            .iter()
            .map(|topic| material(topic))
            .collect::<Vec<_>>();
        let first = select_material_batch(&ordered, &[], &Default::default(), 3);
        assert_eq!(
            first.iter().map(|m| m.topic.as_str()).collect::<Vec<_>>(),
            vec!["农业", "工业能源", "国内消费"]
        );
        let second = select_material_batch(
            &ordered,
            &[material("工业能源")],
            &std::collections::HashSet::from(["农业".to_owned()]),
            3,
        );
        assert_eq!(
            second.iter().map(|m| m.topic.as_str()).collect::<Vec<_>>(),
            vec!["国内消费", "宏观经济"]
        );
        assert!(select_material_batch(&ordered, &[], &Default::default(), 0).is_empty());
        assert_eq!(TOPICS.len(), 19);
        assert!(TOPICS.len() >= QUIZ_GROUPS);
        assert_eq!(
            TOPICS
                .iter()
                .map(|(topic, _)| *topic)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            TOPICS.len()
        );
        assert!(TOPICS
            .iter()
            .all(|(topic, scope)| !topic.is_empty() && !scope.is_empty()));
        assert_eq!(
            topic_scope("医疗卫生"),
            Some("医院、医护人员、医疗机构、诊疗人次")
        );
        assert_eq!(topic_scope("不存在的主题"), None);
        assert_eq!(QUIZ_GROUPS * QUIZ_PER_GROUP, QUIZ_QUESTIONS);
        assert_eq!(QUIZ_SECONDS, 1200);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataCardKind {
    Knowledge,
    Wrong,
}

pub fn data_card_deck(deck: &str) -> Option<(DataCardKind, &str)> {
    let parts = deck.split('/').collect::<Vec<_>>();
    let (kind, category) = match parts.as_slice() {
        ["用户整理", "资料分析", category, "错题"] => (DataCardKind::Wrong, *category),
        ["用户整理", "资料分析", category] => (DataCardKind::Knowledge, *category),
        _ => return None,
    };
    let count = category.chars().count();
    (count > 0
        && count <= 60
        && category != "."
        && category != ".."
        && category != "错题"
        && !category.chars().any(char::is_control))
    .then_some((kind, category))
}

#[cfg(test)]
mod deck_tests {
    use super::*;
    #[test]
    fn generation_accepts_only_user_organized_data_decks() {
        assert_eq!(
            data_card_deck("用户整理/资料分析/乘除变化"),
            Some((DataCardKind::Knowledge, "乘除变化"))
        );
        assert_eq!(
            data_card_deck("用户整理/资料分析/乘除变化/错题"),
            Some((DataCardKind::Wrong, "乘除变化"))
        );
        for old in [
            "资料/乘除变化",
            "资料/乘除变化/错题",
            "资料/错题/乘除变化",
            "资料分析/乘除变化/错题",
            "真题练习/资料分析/乘除变化/错题",
            "用户整理/资料分析/乘除变化/错题/下级",
            "用户整理/资料分析/../错题",
        ] {
            assert_eq!(data_card_deck(old), None, "{old}");
        }
    }
}
