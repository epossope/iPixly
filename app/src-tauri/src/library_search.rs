//! Literal, Unicode-aware metadata search. No image inspection or model inference.
//! Multiword queries match every token across known metadata, not invented photo labels.

pub struct Terms(Vec<String>);
impl Terms {
    pub fn new(query: &str) -> Self {
        Self(query.chars().take(256).collect::<String>().split_whitespace().take(20).map(normalize).filter(|t| !t.is_empty()).collect())
    }
    pub fn matches(&self, fields: &Fields<'_>) -> bool {
        if self.0.is_empty() { return true; }
        let mut text=normalize(fields.path);
        text.push(' '); text.push_str(&normalize(fields.uuid));
        text.push(' '); text.push_str(&normalize(fields.kind));
        if fields.kind == "video" { text.push_str(" видео ролик movie video"); }
        else { text.push_str(" фото фотография фотографии снимок image photo"); }
        if fields.live { text.push_str(" live живое живые лайв"); }
        if fields.favorite { text.push_str(" избранное избранные любимые favorite favorites"); }
        if fields.hidden { text.push_str(" скрытое скрытые hidden"); }
        if let Some(date)=fields.date { append_date(&mut text,date); }
        // Include only a real import date (distinct from the capture date).
        if !fields.imported.is_empty() { append_date(&mut text,fields.imported); }
        self.0.iter().all(|token| text.contains(token))
    }
}
pub struct Fields<'a> { pub path:&'a str, pub uuid:&'a str, pub kind:&'a str, pub date:Option<&'a str>, pub imported:&'a str, pub live:bool, pub favorite:bool, pub hidden:bool }
fn normalize(s:&str)->String { s.to_lowercase().replace('ё',"е") }
fn append_date(text:&mut String,date:&str){
    text.push(' '); text.push_str(&normalize(date));
    let Some(d)=date.get(..10) else{return}; let b=d.as_bytes();
    if b[4]!=b'-'||b[7]!=b'-'||!b.iter().enumerate().all(|(i,c)|i==4||i==7||c.is_ascii_digit()){return}
    let year=&d[..4]; let month=&d[5..7]; let day=&d[8..];
    text.push(' '); text.push_str(&format!("{day}.{month}.{year} {day}/{month}/{year}"));
    let name=match month{"01"=>"январь января january","02"=>"февраль февраля february","03"=>"март марта march","04"=>"апрель апреля april","05"=>"май мая may","06"=>"июнь июня june","07"=>"июль июля july","08"=>"август августа august","09"=>"сентябрь сентября september","10"=>"октябрь октября october","11"=>"ноябрь ноября november","12"=>"декабрь декабря december",_=>""};
    text.push(' ');text.push_str(name);
}
#[cfg(test)] mod tests {
    use super::*;
    fn fields<'a>(path:&'a str)->Fields<'a>{Fields{path,uuid:"photo-123",kind:"photo",date:Some("2025-12-23T12:00:00Z"),imported:"2026-01-01 12:00:00",live:true,favorite:true,hidden:false}}
    #[test] fn unicode_dates_and_media_type(){let f=fields("Imported/Ёлка/IMG_120.JPG");for q in ["ЕЛКА jpg","фото декабрь 2025","23.12.2025","лайв избранное","January 2026","IMG_120"]{assert!(Terms::new(q).matches(&f),"{q}");}assert!(!Terms::new("пляж").matches(&f));assert!(!Terms::new("%.jpg").matches(&f));}
    #[test] fn terms_are_literal_and_bounded(){let f=fields("100%_name.jpg");assert!(Terms::new("100%_name").matches(&f));assert!(!Terms::new("missing").matches(&f));assert!(Terms::new("  ").matches(&f));}
}