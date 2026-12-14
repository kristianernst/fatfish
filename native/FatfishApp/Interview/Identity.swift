import Foundation
import InterviewProtocol
import Security

extension Data {
    var base64URL: String {
        base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    init?(base64URL value: Substring) {
        let base = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        self.init(base64Encoded: base + String(repeating: "=", count: (4 - base.utf8.count % 4) % 4))
        guard self.base64URL == value else { return nil }
    }
}

/// Validate the OpenID identity against the issuer's keys, never against a URL
/// or key supplied by the token. Access tokens are opaque and are never decoded.
struct Identity: Equatable {
    let subject: String
    let email: String?

    private struct Header: Decodable { let kid, alg: String }
    private struct KeySet: Decodable { let keys: [Key] }
    private struct Key: Decodable {
        let kid, kty: String
        let n, e, use, alg: String?
    }
    private struct Claims: Decodable {
        let iss, sub, nonce: String
        let aud: Audience
        let exp, iat: Double
        let nbf: Double?
        let azp, email: String?
        let email_verified: Bool?
    }
    private struct Audience: Decodable {
        let values: [String]
        init(from decoder: Decoder) throws {
            let item = try decoder.singleValueContainer()
            if let value = try? item.decode(String.self) { values = [value] }
            else { values = try item.decode([String].self) }
        }
    }

    static func verify(_ jwt: String, keys: Data, client: String, nonce: String, now: Date) throws -> Identity {
        let pieces = jwt.split(separator: ".", omittingEmptySubsequences: false)
        let decoder = JSONDecoder()
        guard pieces.count == 3, let first = Data(base64URL: pieces[0]),
              let payload = Data(base64URL: pieces[1]), let signature = Data(base64URL: pieces[2]),
              let header = try? decoder.decode(Header.self, from: first),
              header.alg == "RS256", !header.kid.isEmpty,
              let set = try? decoder.decode(KeySet.self, from: keys),
              let jwk = set.keys.first(where: { $0.kid == header.kid }),
              let key = rsaKey(jwk),
              SecKeyVerifySignature(key, .rsaSignatureMessagePKCS1v15SHA256,
                                    Data(pieces[0...1].joined(separator: ".").utf8) as CFData,
                                    signature as CFData, nil),
              let claims = try? decoder.decode(Claims.self, from: payload),
              claims.iss == OpenAIRoute.issuer, claims.nonce == nonce, !nonce.isEmpty,
              claims.aud.values.contains(client), claims.azp.map({ $0 == client }) ?? (claims.aud.values.count == 1),
              claims.exp > now.timeIntervalSince1970, claims.iat <= now.timeIntervalSince1970 + 60,
              (claims.nbf ?? 0) <= now.timeIntervalSince1970 + 60,
              !claims.sub.isEmpty, claims.sub.utf8.count <= 512 else { throw InterviewIssue.verification }
        let email = claims.email.flatMap { value -> String? in
            guard claims.email_verified == true, value.utf8.count <= 320,
                  value.contains("@"), value.unicodeScalars.allSatisfy({ !$0.properties.isBidiControl
                      && !CharacterSet.controlCharacters.contains($0) }) else { return nil }
            return value
        }
        return Identity(subject: claims.sub, email: email)
    }

    /// Convert a public JWK to a transient PKCS#1 public key. Nothing is imported
    /// into a persistent credential store.
    private static func rsaKey(_ key: Key) -> SecKey? {
        guard key.kty == "RSA", key.alg == nil || key.alg == "RS256", key.use == nil || key.use == "sig",
              let n = key.n, let e = key.e,
              let modulus = Data(base64URL: n[...]), (256...1_024).contains(modulus.count),
              let exponent = Data(base64URL: e[...]), (1...8).contains(exponent.count) else { return nil }
        func tlv(_ tag: UInt8, _ body: Data) -> Data {
            var data = Data([tag])
            let count = body.count
            if count < 128 { data.append(UInt8(count)) }
            else if count < 256 { data.append(contentsOf: [0x81, UInt8(count)]) }
            else { data.append(contentsOf: [0x82, UInt8(count >> 8), UInt8(count & 255)]) }
            data.append(body)
            return data
        }
        func integer(_ value: Data) -> Data {
            tlv(0x02, value[0] & 0x80 == 0 ? value : Data([0]) + value)
        }
        let pkcs1 = tlv(0x30, integer(modulus) + integer(exponent))
        let attributes: [CFString: Any] = [kSecAttrKeyType: kSecAttrKeyTypeRSA,
                                          kSecAttrKeyClass: kSecAttrKeyClassPublic]
        return SecKeyCreateWithData(pkcs1 as CFData, attributes as CFDictionary, nil)
    }
}
