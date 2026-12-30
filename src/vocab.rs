//! Palavras do usuário: as que o modelo deve preferir e as que devem ser trocadas no texto.
//!
//! Formato: itens separados por vírgula, ponto e vírgula ou linha. `QGBT` faz o modelo preferir
//! a palavra e a escreve assim; `coordena uei = CoordenaWay` troca o que ele costuma escrever.

#[derive(Debug, Default, PartialEq)]
pub struct Vocab {
    pub phrases: Vec<String>,
    /// (como aparece, como deve ficar), da mais longa para a mais curta.
    rules: Vec<(Vec<char>, String)>,
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

fn sentence_start(before: &[char]) -> bool {
    before
        .iter()
        .rev()
        .find(|c| !c.is_whitespace())
        .is_none_or(|c| ".!?…:".contains(*c))
}

impl Vocab {
    pub fn parse(text: &str) -> Vocab {
        let mut v = Vocab::default();
        for entry in text.split([',', ';', '\n', '\r']) {
            let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let (heard, written) = match entry.split_once('=') {
                Some((a, b)) => (clean(a), clean(b)),
                None => (clean(entry), clean(entry)),
            };
            if heard.is_empty() || written.is_empty() {
                continue;
            }
            v.rules.push((heard.chars().collect(), written.clone()));
            if !v.phrases.contains(&written) {
                v.phrases.push(written);
            }
        }
        v.rules.sort_by_key(|r| std::cmp::Reverse(r.0.len()));
        v
    }

    pub fn apply(&self, text: &str) -> String {
        if self.rules.is_empty() {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < chars.len() {
            let starts = i == 0 || !chars[i - 1].is_alphanumeric();
            let rule = self.rules.iter().find(|(heard, _)| {
                let end = i + heard.len();
                starts
                    && end <= chars.len()
                    && chars[i..end].iter().zip(heard).all(|(a, b)| same(*a, *b))
                    && chars.get(end).is_none_or(|c| !c.is_alphanumeric())
            });
            let Some((heard, written)) = rule else {
                out.push(chars[i]);
                i += 1;
                continue;
            };
            let mut letters = written.chars();
            match letters.next() {
                // começo de frase continua com maiúscula
                Some(first) if chars[i].is_uppercase() && sentence_start(&chars[..i]) => {
                    out.extend(first.to_uppercase());
                    out.push_str(letters.as_str());
                }
                _ => out.push_str(written),
            }
            i += heard.len();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_words_and_replacements() {
        let v = Vocab::parse("QGBT, eletroduto;\r\n coordena  uei = CoordenaWay ,, = x, y =");
        assert_eq!(v.phrases, ["QGBT", "eletroduto", "CoordenaWay"]);
        assert_eq!(v.rules.len(), 3);
        assert_eq!(Vocab::parse("a = Revit, b = Revit").phrases, ["Revit"]);
        assert_eq!(Vocab::parse("  "), Vocab::default());
    }

    #[test]
    fn replaces_whole_words_only() {
        let v = Vocab::parse("QGBT, coordena uei = CoordenaWay, pra = para, rede = malha");
        assert_eq!(v.apply("O qgbt do Coordena uei."), "O QGBT do CoordenaWay.");
        assert_eq!(
            v.apply("Pra mim, comprar pra você"),
            "Para mim, comprar para você"
        );
        assert_eq!(v.apply("parede e rede"), "parede e malha");
        assert_eq!(v.apply("ação"), "ação");
        assert_eq!(v.apply(""), "");
    }

    #[test]
    fn lowercase_words_do_not_undo_capitals() {
        assert_eq!(
            Vocab::parse("eletroduto").apply("Eletroduto novo"),
            "Eletroduto novo"
        );
        assert_eq!(
            Vocab::parse("eletroduto").apply("O Eletroduto. Eletroduto novo"),
            "O eletroduto. Eletroduto novo"
        );
    }
}
