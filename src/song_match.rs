//! 歌曲匹配：判断「正在播放的这首」与来源返回的候选是不是同一首。
//!
//! 这里刻意做成「规则 + 打分」而不是逐首打补丁，原因是播放侧的歌名来自各方播放器和 B 站页面，
//! 括号里的版本说明、中文副标题、混进歌手的频道名每天都在变，写死某个词的比较迟早会漏。
//! 三段式：
//! 1. 拆解：括号内容一律拆出来当标注（版本词进 `TAGS`，中文副标题丢掉），歌名只留主干，
//!    歌手拆成集合，`feat./ft.` 的署名从歌名移到歌手。
//! 2. 比较：歌名主干、歌手集合、时长各自给一个 0..1 的相似度。
//! 3. 决策：加权求和，同时用几条硬规则挡掉确定不是同一份录音的候选（Live 对不上 Live 等）。
//!
//! 加新歌通常什么都不用改；只有出现新的版本用词时才往 `TAGS` 里加一行，并补一条表驱动用例。

use std::collections::BTreeSet;

/// 括号里常见的版本/用途标注。顺序有意义：命中多个时按先命中的算。
const TAGS:&[(&str,Kind)]=&[
    ("offvocal",Kind::Instrumental),
    ("instrumental",Kind::Instrumental),
    ("karaoke",Kind::Karaoke),
    ("acoustic",Kind::Acoustic),
    ("unplugged",Kind::Acoustic),
    ("nightcore",Kind::Speed),
    ("spedup",Kind::Speed),
    ("slowed",Kind::Slowed),
    ("remix",Kind::Remix),
    ("demo",Kind::Demo),
    ("live",Kind::Live),
    ("concert",Kind::Live),
    ("cover",Kind::Cover),
    ("伴奏",Kind::Instrumental),
    ("纯音乐",Kind::Instrumental),
    ("伴唱",Kind::Karaoke),
    ("不插电",Kind::Acoustic),
    ("现场",Kind::Live),
    ("演唱会",Kind::Live),
    ("混音",Kind::Remix),
    ("翻唱",Kind::Cover),
    ("加速",Kind::Speed),
    ("降速",Kind::Slowed),
    ("dj",Kind::Dj),
    // 以下是「同一份录音的另一种叫法」：不影响是否匹配，只在时长放宽时参与判断。
    ("taylorsversion",Kind::Rerecorded),
    ("rerecorded",Kind::Rerecorded),
    ("重录",Kind::Rerecorded),
    ("remaster",Kind::Remaster),
    ("母带",Kind::Remaster),
    ("fromthevault",Kind::Vault),
    ("10minuteversion",Kind::LongForm),
];

/// 括号里的噪声：平台、画质、频道自夸之类，保留会污染歌名。
const NOISE:&[&str]=&[
    // 平台/画质/频道自夸
    "officialmusicvideo","officialvideo","officialaudio","musicvideo",
    "高音质","高清","超清","无损","试听","完整版","音源","纯享","可视化","字幕版","官方",
    "hires","1080p","4k","mv","audio",
    // 发行标记：歌词本身不变，各平台写法不同，不该影响匹配
    "official","lyrics","lyricvideo","explicit","clean",
];

#[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Debug)]
pub(crate) enum Kind {
    Live,Remix,Acoustic,Instrumental,Karaoke,Cover,Dj,Speed,Slowed,Demo,
    Rerecorded,Remaster,Vault,LongForm,
}

impl Kind {
    /// 会改变录音本身的标注：两侧对不上就不是同一份录音，时长容差也不放宽。
    fn version(self)->bool {
        matches!(self,Kind::Live|Kind::Remix|Kind::Acoustic|Kind::Instrumental|Kind::Karaoke|Kind::Cover|Kind::Dj|Kind::Speed|Kind::Slowed|Kind::Demo)
    }
}

/// 拆解后的歌名与歌手。
#[derive(Clone,Default,Debug)]
pub(crate) struct Song {
    /// 归一化主干（小写、只留字母数字），括号内容已剥离。
    pub core:String,
    /// 没被识别成标签、但保留在歌名里的括号内容（多为英文副标题），拼在主干后面一起比较。
    pub extras:Vec<String>,
    pub tags:BTreeSet<Kind>,
    /// 归一化歌手集合（已排序去重）。
    pub artists:Vec<String>,
    /// 归一化后的整串歌手字段，用于「混进了副标题/频道名」时的包含比较。
    pub raw_artist:String,
    /// 播放侧已经在歌名里写明了 feat 署名：这时候选的歌手集合必须完全一致。
    pub explicit_credit:bool,
}

pub(crate) fn parse(title:&str,artist:&str)->Song {
    let (plain,tags,extras,bracket_guests)=split_brackets(title);
    let (plain,title_guests)=take_feature(&plain);
    let (lead_artist,featured)=take_feature(artist);
    let entered=[&bracket_guests,&title_guests,&featured].iter().any(|s|!s.trim().is_empty());
    let guests=[bracket_guests,title_guests,featured].iter().filter(|s|!s.trim().is_empty()).cloned().collect::<Vec<_>>().join("/");
    let joined=format!("{lead_artist}/{guests}");
    let raw_artist=normalized(&joined);
    let mut core=normalized(&plain);
    // 不带括号的「10 Minute Version」也当成同一类标注。
    let mut tags: BTreeSet<Kind>=tags.into_iter().collect();
    if core.contains("10minuteversion") {tags.insert(Kind::LongForm);}
    if core.contains("taylorsversion") {tags.insert(Kind::Rerecorded);core=core.replace("taylorsversion","");}
    Song{core,extras, tags, artists:artist_set(&joined), raw_artist, explicit_credit:entered}
}

impl Song {
    /// 主干连同保留下来的英文副标题，用于包含比较。
    fn extended(&self)->String {
        format!("{}{}",self.core,self.extras.iter().map(|s|normalized(s)).collect::<Vec<_>>().join(""))
    }
}

/// 搜索用的歌名：去掉括号内容（版本说明、噪声、副标题），保留原大小写和空格。
pub(crate) fn plain_title(text:&str)->String {
    let (plain,_,_,guests)=split_brackets(text);
    let plain=plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.trim().is_empty() && !guests.trim().is_empty() {return text.trim().to_owned();}
    plain
}

/// 括号内容拆成「标签」「保留的副标题」「feat 署名」。
fn split_brackets(text:&str)->(String,Vec<Kind>,Vec<String>,String) {
    let mut plain=String::new();
    let mut tags=Vec::new();
    let mut extras=Vec::new();
    let mut guests=String::new();
    let mut chars=text.chars().peekable();
    while let Some(ch)=chars.next() {
        let close=match ch {'('=>Some(')'),'（'=>Some('）'),'['=>Some(']'),'【'=>Some('】'),'「'=>Some('」'),'《'=>Some('》'),_=>None};
        let Some(close)=close else {plain.push(ch);continue;};
        let mut inner=String::new();
        let mut closed=false;
        for c in chars.by_ref() {
            if c==close {closed=true;break;}
            inner.push(c);
        }
        if !closed {plain.push(ch);plain.push_str(&inner);continue;}
        let (rest,feature)=take_feature(&inner);
        if !feature.is_empty() {
            if !guests.is_empty() {guests.push(' ');}
            guests.push_str(&feature);
            if !rest.trim().is_empty() {plain.push(' ');plain.push_str(&rest);}
            continue;
        }
        match classify(&inner) {
            Some(Inner::Tag(kind))=>tags.push(kind),
            // 噪声和中文副标题都不进歌名。
            Some(Inner::Noise)=>{}
            None=>{
                if inner.chars().any(is_cjk) {
                    // 中文副标题（「回忆太清晰」「百万级装备试听」之类），不进歌名。
                } else {
                    extras.push(inner);
                }
            }
        }
    }
    (plain,tags,extras,guests)
}

/// 括号内容的归类结果：版本标签、噪声，或「不认识但可能算歌名一部分」。
enum Inner { Tag(Kind), Noise }

/// 括号内容归类：先认版本词，再认噪声，都不认返回 `None`。
fn classify(inner:&str)->Option<Inner> {
    let key=normalized(inner);
    if key.is_empty() {return None;}
    // 除按分隔符切词外，把整串也算一个词，好认 Hi-Res、Off-Vocal 这类带连字符的写法。
    let mut tokens=inner.split(|c:char|!c.is_alphanumeric()).map(|t|t.to_lowercase()).filter(|t|!t.is_empty()).collect::<Vec<_>>();
    tokens.push(key.clone());
    for (word,kind) in TAGS {
        if keyword_hit(&key,&tokens,*word) {return Some(Inner::Tag(*kind));}
    }
    for word in NOISE {
        if keyword_hit(&key,&tokens,*word) {return Some(Inner::Noise);}
    }
    None
}

/// 拉丁关键词按「整词或词首」匹配，避免 olive 里的 live、mixdown 里的 dj 这类误命中；
/// 够长的关键词（多词连写，如 taylorsversion）改用整串包含。
fn keyword_hit(key:&str,tokens:&[String],word:&str)->bool {
    if word.is_ascii() && word.len()<8 {
        return tokens.iter().any(|t|t==word || t.starts_with(word));
    }
    key.contains(word) || tokens.iter().any(|t|t.starts_with(word))
}

/// 从文本里取出 `feat./ft.` 后面的署名并去掉这一段。
fn take_feature(text:&str)->(String,String) {
    static FEATURE:std::sync::OnceLock<regex::Regex>=std::sync::OnceLock::new();
    let pattern=FEATURE.get_or_init(||regex::Regex::new(r"(?i)\b(?:feat(?:uring)?|ft)(?:\.\s*|\s+)([^()（）\[\]]+)[)）\]]?\s*$").unwrap());
    match pattern.captures(text) {
        Some(c)=>(text[..c.get(0).map(|m|m.start()).unwrap_or(0)].trim_end_matches([' ','(','（','[',',','、']).to_owned(),c.get(1).map(|m|m.as_str()).unwrap_or_default().trim().to_owned()),
        None=>(text.trim().to_owned(),String::new()),
    }
}

fn is_cjk(c:char)->bool {
    matches!(c as u32,0x3040..=0x30FF|0x3400..=0x4DBF|0x4E00..=0x9FFF|0xAC00..=0xD7AF|0xF900..=0xFAFF)
}

pub(crate) fn normalized(text:&str)->String {
    text.chars().flat_map(char::to_lowercase).filter(|c|c.is_alphanumeric()).collect()
}

/// 歌手字段拆成单个人名。各家写法的分隔符都收一遍。
pub(crate) fn artist_set(artist:&str)->Vec<String> {
    let mut parts=artist.split(['/','、',',','，','&',';','；','|','·']).map(normalized).filter(|s|!s.is_empty()).collect::<Vec<_>>();
    parts.sort();parts.dedup();parts
}

/// 一次比较的结果，分数只用于排序和阈值。
#[derive(Clone,Copy,Debug)]
pub(crate) struct Scored {
    pub score:f64,
    /// 同一份录音（歌名、歌手、标注都对得上），时长差异只影响排序。
    pub same_release:bool,
    /// 歌手集合完全一致：有这种候选时只用它们，不混进主艺人放宽的一档。
    pub exact_credit:bool,
}

/// 打分。返回 `None` 表示可以确定不是同一份录音。
pub(crate) fn compare(played:&Song,candidate:&Song,played_secs:f64,candidate_secs:f64)->Option<Scored> {
    // 1. 版本标注：候选带了播放侧没有的版本词，就不是同一份录音；播放侧的版本词候选也得有。
    if candidate.tags.iter().any(|k|k.version() && !played.tags.contains(k)) {return None;}
    if played.tags.iter().any(|k|k.version() && !candidate.tags.contains(k)) {return None;}
    // 2. 歌名、歌手
    // 没认出来的括号标注（movie ver.、英文版之类）两侧必须一致，否则是另一个版本。
    if played.extras.iter().map(|s|normalized(s)).collect::<Vec<_>>()!=candidate.extras.iter().map(|s|normalized(s)).collect::<Vec<_>>() {return None;}
    let title=title_affinity(played,candidate);
    if title<=0.0 {return None;}
    let artist=artist_affinity(played,candidate);
    if artist<=0.0 {return None;}
    // 3. 时长：剪辑、试听片段只有身份确凿（歌名歌手标注都对得上）时才放宽。
    let known=played_secs>0.0 && candidate_secs>0.0;
    let difference=(candidate_secs-played_secs).abs();
    let in_window=known && difference<=(played_secs*0.03).max(10.0);
    let same_release=title>=0.95 && artist>=0.9 && played.tags.is_superset(&candidate.tags);
    if known && !in_window && !same_release {return None;}
    let duration=if !known {0.6}
        else if in_window {1.0}
        else {let span=played_secs.max(candidate_secs);0.5+0.5*(1.0-(difference/span).min(1.0))};
    let exact_credit=!played.artists.is_empty() && played.artists==candidate.artists;
    Some(Scored{score:4.0*title+3.0*artist+2.0*duration,same_release,exact_credit})
}

/// 歌名相似度：主干一字不差最高，其次是包含关系，最后退到编辑距离。
fn title_affinity(a:&Song,b:&Song)->f64 {
    if a.core.is_empty() || b.core.is_empty() {return 0.0;}
    if a.core==b.core {return 1.0;}
    if let Some(score)=containment(&a.extended(),&b.extended()) {return score;}
    let ratio=levenshtein_ratio(&a.core,&b.core);
    if ratio>=0.85 {return ratio*0.9;}
    0.0
}

/// 包含关系只认「短的是长的开头」：播放侧多出来的内容通常是页面附加在歌名后面的噪声
/// （「You Need To Calm Down 百万级装备试听」），而多出来的前缀往往意味着另一首歌（Other Track）。
fn containment(long:&str,short:&str)->Option<f64> {
    let (long,short)=if long.chars().count()>=short.chars().count() {(long,short)} else {(short,long)};
    if short.chars().count()<4 || long==short {return None;}
    long.starts_with(short).then_some(0.85)
}

fn artist_affinity(a:&Song,b:&Song)->f64 {
    // 一侧没有歌手信息时无法确认身份，按不匹配处理（旧规则也是如此）。
    if a.artists.is_empty() || b.artists.is_empty() {return 0.0;}
    if a.artists==b.artists {return 1.0;}
    // 歌名里已经写明 feat 署名时，候选的歌手集合必须一字不差，否则是另一个版本。
    if a.explicit_credit {return 0.0;}
    let within=|x:&[String],y:&[String]|x.iter().all(|s|y.contains(s));
    // 播放侧报了多位歌手，候选少了谁就不是这一版。
    if a.artists.len()>1 && !within(&a.artists,&b.artists) {return 0.0;}
    if within(&a.artists,&b.artists) || within(&b.artists,&a.artists) {return 0.85;}
    // 歌手字段里混进了中文副标题、频道名之类：整串包含仍算同一人。
    // 只认多出来的部分带中文的情况，「Artist」被「Cover Artist」包含并不等于同一位歌手。
    if noise_suffix(&a.raw_artist,&b.raw_artist) || noise_suffix(&b.raw_artist,&a.raw_artist) {return 0.7;}
    0.0
}

/// `long` 在 `short` 之后多出来的那截是不是中文噪声。
fn noise_suffix(long:&str,short:&str)->bool {
    if short.chars().count()<4 {return false;}
    match long.find(short) {Some(at)=>long[at+short.len()..].chars().any(is_cjk),None=>false}
}

fn levenshtein_ratio(a:&str,b:&str)->f64 {
    let a=a.chars().collect::<Vec<_>>();
    let b=b.chars().collect::<Vec<_>>();
    if a.is_empty() && b.is_empty() {return 1.0;}
    if a.len()>120 || b.len()>120 {return 0.0;}
    let mut previous=(0..=b.len()).collect::<Vec<_>>();
    let mut current=vec![0;b.len()+1];
    for (i,ca) in a.iter().enumerate() {
        current[0]=i+1;
        for (j,cb) in b.iter().enumerate() {
            let cost=usize::from(ca!=cb);
            current[j+1]=(previous[j]+cost).min(previous[j+1]+1).min(current[j]+1);
        }
        std::mem::swap(&mut previous,&mut current);
    }
    1.0-previous[b.len()] as f64/(a.len().max(b.len()) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_become_tags_and_chinese_subtitles_are_dropped(){
        let s=parse("「回忆太清晰」All Too Well (10 Minute Version) (Taylor's Version) (From The Vault)","Taylor Swift");
        assert_eq!(s.core,"alltoowell");
        assert!(s.tags.contains(&Kind::LongForm) && s.tags.contains(&Kind::Rerecorded) && s.tags.contains(&Kind::Vault));
        assert_eq!(s.artists,artist_set("Taylor Swift"));
        let live=parse("晴天 (Live)","周杰伦");
        assert!(live.tags.contains(&Kind::Live));assert_eq!(live.core,"晴天");
    }

    #[test]
    fn feature_credits_move_from_title_to_artists(){
        let s=parse("Track (feat. Guest)","Artist");
        assert_eq!(s.core,"track");
        assert_eq!(s.artists,artist_set("Artist/Guest"));
        assert_eq!(parse("Track","Artist feat. Guest").artists,artist_set("Artist/Guest"));
    }

    #[test]
    fn metadata_noise_does_not_block_the_match(){
        // B 站合集页常把中文副标题、画质标签塞进歌名和歌手字段。
        let played=parse("You Need To Calm Down 百万级装备试听【Hi-Res】","Taylor Swift");
        let candidate=parse("You Need To Calm Down","Taylor Swift");
        assert!(compare(&played,&candidate,174.0,174.0).is_some());
        let dirty=parse("Style","Taylor Swift 百万级装备试听");
        let clean=parse("Style","Taylor Swift");
        assert!(compare(&dirty,&clean,231.0,231.0).is_some());
    }

    #[test]
    fn version_tags_that_change_the_recording_must_match(){
        let studio=parse("Track","Artist");
        let live=parse("Track (Live)","Artist");
        assert!(compare(&studio,&live,200.0,200.0).is_none(),"Studio 播放不能拿 Live 的歌词");
        assert!(compare(&live,&studio,200.0,200.0).is_none());
        let remix=parse("Track (Remix)","Artist");
        assert!(compare(&live,&remix,200.0,200.0).is_none());
    }

    #[test]
    fn clipped_video_keeps_matching_its_own_track(){
        // 合集里的剪辑版比原曲短得多：身份确凿时按原曲歌词显示。
        let played=parse("Style (Taylor's Version)","Taylor Swift");
        let candidate=parse("Style","Taylor Swift");
        assert!(compare(&played,&candidate,110.0,231.0).is_some());
        // 但身份不确凿（署名不同）时不能这么放宽。
        let lead=parse("Loop","雄之助");
        let other=parse("Loop","雄之助、WaMi");
        assert!(compare(&lead,&other,240.0,185.0).is_none());
    }

    #[test]
    fn covers_by_other_artists_are_rejected(){
        let played=parse("Style","Taylor Swift");
        for (title,artist) in [("Style","Ana Done"),("Style","Various Artists"),("Different Track","Taylor Swift")] {
            assert!(compare(&played,&parse(title,artist),231.0,231.0).is_none(),"{title}/{artist} 不该匹配");
        }
    }
}