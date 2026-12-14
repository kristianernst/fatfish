import Foundation

// The words the interviewer listens for. A question may quote one of these, in the person's
// language, but never what was on the screen or what was said around it.

extension WalkthroughInterviewer {
    /// Text folded for matching: lowercased, width-folded, and optionally without diacritics
    /// (OCR often drops them). Clauses keep a multi-word cue from matching across a full stop.
    struct Words {
        let flat: String
        let clauses: [[String]]
        let spaced: String
        var tokens: [String] { clauses.flatMap { $0 } }

        init(_ text: String, diacritics: Bool = false) {
            var options: String.CompareOptions = [.caseInsensitive, .widthInsensitive]
            if diacritics { options.insert(.diacriticInsensitive) }
            flat = text.folding(options: options, locale: nil).lowercased()
            clauses = flat.split { ".!?;:,…\n\r。！？、，；：".contains($0) }
                .map { $0.split { !($0.isLetter || $0.isNumber) }.map(String.init) }
                .filter { !$0.isEmpty }
            spaced = " " + clauses.map { $0.joined(separator: " ") }.joined(separator: " | ") + " "
        }

        /// The phrase appears as whole words, or as a run of characters in a script without spaces.
        func mentions(_ phrase: String) -> Bool {
            let words = Words(phrase)
            guard !words.tokens.isEmpty else { return false }
            if words.flat.unicodeScalars.contains(where: Cues.isUnspaced) {
                return flat.contains(words.flat.trimmingCharacters(in: .whitespaces))
            }
            return spaced.contains(" " + words.tokens.joined(separator: " ") + " ")
        }
    }

    struct Lexicon: Sendable {
        struct Cue: Sendable {
            let word: String
            let key: String
            let unspaced: Bool
        }

        let cues: [Cue]
        let diacritics: Bool
        /// A cue may start a longer word: "ungültig" in "ungültige", "fejl" in "fejlede".
        let stems: Bool

        init(_ words: [String], diacritics: Bool = false, stems: Bool = false) {
            self.diacritics = diacritics
            self.stems = stems
            cues = words.compactMap { word in
                let folded = Words(word, diacritics: diacritics)
                let unspaced = folded.flat.unicodeScalars.contains(where: Cues.isUnspaced)
                let key = unspaced ? folded.flat : folded.tokens.joined(separator: " ")
                return key.isEmpty ? nil : Cue(word: word, key: key, unspaced: unspaced)
            }
        }

        /// The most specific cue the text contains: "inválido" rather than the "invalid" it
        /// also starts with, so the quoted word is the one on screen. Ties keep list order.
        func first(in text: String) -> String? {
            guard !text.isEmpty else { return nil }
            let words = Words(text, diacritics: diacritics)
            var best: Cue?
            for cue in cues where (best?.key.count ?? 0) < cue.key.count {
                let found = cue.unspaced
                    ? words.flat.contains(cue.key)
                    : words.spaced.contains(" " + cue.key + (stems ? "" : " "))
                if found { best = cue }
            }
            return best?.word
        }
    }

    enum Cues {
        static func isUnspaced(_ scalar: Unicode.Scalar) -> Bool {
            switch scalar.value {
            case 0x1100...0x11FF, 0x3040...0x30FF, 0x3400...0x4DBF, 0x4E00...0x9FFF,
                0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFF66...0xFF9F: true
            default: false
            }
        }

        /// Text on screen that reads as an error, a warning or a validation message.
        static let problem = Lexicon([
            "error", "failed", "failure", "invalid", "required", "denied", "not allowed", "try again",
            "incorrect", "cannot be empty", "must be", "unable to", "exception", "warning",
            "fejl", "ugyldig", "påkrævet", "mislykkedes", "afvist", "prøv igen", "skal udfyldes",
            "fehler", "ungültig", "erforderlich", "pflichtfeld", "fehlgeschlagen", "verweigert", "erneut versuchen",
            "erreur", "invalide", "obligatoire", "échec", "échoué", "refusé", "réessayer", "requis",
            "inválido", "obligatorio", "requerido", "falló", "denegado", "inténtalo de nuevo", "incorrecto",
            "erro", "obrigatório", "falhou", "negado", "tente novamente",
            "errore", "non valido", "obbligatorio", "non riuscito", "negato", "riprova",
            "fout", "ongeldig", "verplicht", "mislukt", "geweigerd", "probeer opnieuw",
            "ogiltig", "obligatorisk", "misslyckades", "nekad", "försök igen",
            "feil", "påkrevd", "mislyktes", "avvist", "prøv igjen",
            "エラー", "失敗", "必須", "無効", "入力してください",
            "错误", "錯誤", "失败", "必填", "无效", "無效",
            "오류", "실패", "필수", "유효하지",
        ], diacritics: true, stems: true)

        /// Swedish "fel" is too short to stem: "felt", "feline".
        static let shortProblem = Lexicon(["fel"], diacritics: true)

        static func trouble(in text: String) -> String? {
            problem.first(in: text) ?? shortProblem.first(in: text)
        }

        /// Text on screen that reads as a finished action. Words that also label a button
        /// ("Save", "Done", 保存, 完成) are left out: a new button is not a result.
        static let success = Lexicon([
            "saved", "success", "completed", "confirmed", "submitted", "approved", "published", "thank you",
            "gemt", "gennemført", "bekræftet", "godkendt", "tak for",
            "gespeichert", "erfolgreich", "abgeschlossen", "bestätigt", "vielen dank",
            "enregistré", "réussi", "terminé", "confirmé", "envoyé", "merci",
            "guardado", "completado", "confirmado", "enviado", "éxito", "gracias",
            "concluído", "sucesso", "obrigado",
            "salvato", "completato", "confermato", "inviato", "grazie",
            "opgeslagen", "voltooid", "bevestigd", "verzonden", "gelukt",
            "sparad", "sparat", "slutförd", "bekräftad", "skickat",
            "lagret", "fullført", "bekreftet",
            "保存しました", "完了しました", "成功", "送信しました", "ありがとう",
            "已保存", "已完成", "已提交", "已发送", "已發送",
            "저장되", "완료되", "성공",
        ], diacritics: true, stems: true)

        /// Pointing words that leave the referent to the picture. English "this" and "that" are
        /// handled in `pointing(in:)`: as determiners they name something.
        static let deixis = Lexicon([
            "here", "over there", "right there", "this one", "that one",
            "det her", "den her", "dette her", "lige her", "herovre", "herinde",
            "hier", "das da", "dort",
            "ici", "ça", "ceci", "cela", "celui ci", "celle ci", "là",
            "aquí", "acá", "esto", "eso", "ahí", "allí",
            "aqui", "isto", "isso", "aí",
            "qua", "questo qui", "questa qui", "lì",
            "dit hier", "daar",
            "här", "det här", "den här", "där",
            "her borte",
            "ここ", "これ", "こっち", "こちら",
            "这里", "這裡", "这儿", "这个", "這個", "那里", "那個", "那个",
            "여기", "이거", "이것", "저기",
        ])

        private static let thisFollowers: Set<String> = [
            "is", "isn", "was", "wasn", "one", "thing", "part", "bit", "stuff", "should", "shouldn",
            "needs", "does", "doesn", "has", "here", "there", "right", "s", "looks", "seems", "too", "again", "as",
        ]
        private static let thatFollowers: Set<String> = ["one", "thing", "part", "bit", "stuff", "here", "there"]

        static func pointing(in spoken: String) -> String? {
            if let word = deixis.first(in: spoken) { return word }
            for clause in Words(spoken).clauses {
                for (index, token) in clause.enumerated() where token == "this" || token == "that" {
                    let next = clause.indices.contains(index + 1) ? clause[index + 1] : nil
                    let followers = token == "this" ? thisFollowers : thatFollowers
                    if next.map(followers.contains) ?? true { return token }
                }
            }
            return nil
        }

        /// The person said they had not decided.
        static let hedge = Lexicon([
            "maybe", "perhaps", "not sure", "unsure", "don't know", "dunno", "undecided", "not decided",
            "måske", "ikke sikker", "ved ikke",
            "vielleicht", "nicht sicher", "weiß nicht", "weiss nicht",
            "peut-être", "pas sûr", "pas sûre", "sais pas",
            "quizás", "quizá", "tal vez", "no estoy seguro", "no estoy segura", "no sé",
            "talvez", "não tenho certeza", "não sei",
            "forse", "non sono sicuro", "non sono sicura", "non so",
            "misschien", "weet niet", "niet zeker",
            "kanske", "inte säker", "vet inte",
            "kanskje", "vet ikke",
            "たぶん", "多分", "かもしれ", "わからない", "分からない",
            "也许", "或许", "不确定", "不確定", "不知道",
            "아마", "모르겠",
        ])

        /// The person said an action did not do anything.
        static let frustration = Lexicon([
            "nothing happens", "nothing happened", "doesn't work", "does not work", "didn't work",
            "not working", "isn't working", "again", "stuck",
            "virker ikke", "sker ikke noget", "sker ingenting", "igen",
            "funktioniert nicht", "passiert nichts", "geht nicht", "nochmal", "schon wieder",
            "marche pas", "fonctionne pas", "rien ne se passe", "encore",
            "no funciona", "no pasa nada", "otra vez", "de nuevo",
            "não funciona", "nada acontece", "de novo",
            "non funziona", "non succede niente", "di nuovo",
            "werkt niet", "gebeurt niets", "nog een keer", "opnieuw",
            "fungerar inte", "händer inget",
            "fungerer ikke", "skjer ingenting", "igjen",
            "動かない", "反応しない", "何も起きない", "何も起こらない",
            "没反应", "沒反應", "没有反应", "不行", "没用",
            "안 돼", "안돼", "반응이 없",
        ])

        /// The person said something must stay as it is.
        static let constraint = Lexicon([
            "don't touch", "do not touch", "don't change", "do not change", "leave this", "leave it",
            "leave that", "keep this", "keep it", "keep that", "as is", "stay as", "stays as", "must not",
            "untouched", "unchanged", "should not change", "shouldn't change",
            "rør ikke", "ikke røre", "ikke ændre", "ikke ændres", "må ikke", "lad være", "lad den", "lad det", "behold", "uændret",
            "nicht anfassen", "nicht ändern", "lass das", "lass es", "so lassen", "behalten", "unverändert",
            "ne touche pas", "ne pas toucher", "ne change pas", "ne pas changer", "laisse", "garde",
            "no toques", "no tocar", "no cambies", "no cambiar", "déjalo", "mantén", "mantener",
            "não mexa", "não mexer", "não mude", "não mudar", "mantenha", "manter",
            "non toccare", "non cambiare", "lascia", "mantieni",
            "niet aankomen", "niet veranderen", "laat dit", "laat het", "behouden",
            "rör inte", "ändra inte", "låt den", "låt det", "behåll",
            "ikke rør", "ikke endre", "la være",
            "触らない", "変えない", "そのまま",
            "不要动", "别动", "不要改", "别改", "保持不变",
            "건드리지", "바꾸지", "그대로",
        ])

        /// The person said what should happen.
        static let expectation = Lexicon([
            "should", "supposed to", "expected", "expect", "needs to", "want it to",
            "skal", "burde", "forventer", "forventet",
            "sollte", "soll", "erwartet",
            "devrait", "doit", "censé",
            "debería", "debe", "esperaba", "se supone",
            "deveria", "devia", "esperava",
            "dovrebbe", "deve",
            "zou moeten", "moet", "verwacht",
            "borde", "ska", "förväntade",
            "はず", "べき",
            "应该", "應該", "本来", "本來",
            "해야", "돼야",
        ])

        /// Words that carry no referent when deciding whether narration already named its subject.
        static let filler: Set<String> = [
            "here", "there", "this", "that", "these", "those", "what", "when", "where", "which", "with",
            "from", "into", "onto", "have", "been", "were", "they", "them", "then", "than", "just",
            "like", "will", "would", "should", "could", "does", "doesn", "want", "look", "looks",
            "click", "clicked", "thing", "things", "stuff", "also", "some", "very", "really", "okay",
            "yeah", "about", "because", "maybe", "right", "over", "isn", "wasn", "going", "gonna",
            "ikke", "skal", "bare", "lige", "dette", "denne", "nicht", "diese", "dieser", "dieses",
            "eine", "einen", "aber", "auch", "dass", "esto", "esta", "este", "aquí", "pero", "para",
            "como", "isso", "isto", "aqui", "questo", "questa", "deze", "daar", "också", "inte",
        ]
    }
}
