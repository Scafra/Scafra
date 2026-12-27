#!/usr/bin/env bash
# Makes the signed answers for the tests with xmlsec1, which is another
# implementation than the one that is tested. The keys are thrown away.
set -euo pipefail
cd "$(dirname "$0")"
keys="$(mktemp -d)"
trap 'rm -rf "$keys"' EXIT
make_key() {
    local name="$1"
    shift
    openssl req -x509 -nodes -days 36500 -subj "/CN=$name" -keyout "$keys/$name.key" \
        -out "$name.pem" "$@" 2>/dev/null
}
make_key rsa -newkey rsa:2048
make_key other -newkey rsa:2048
make_key short -newkey rsa:1024
make_key ec -newkey ec -pkeyopt ec_paramgen_curve:P-256

signature() { # id, algorithm, digest
    cat <<XML
<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="$2"/><ds:Reference URI="#$1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs #default"/></ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="$3"/><ds:DigestValue/></ds:Reference></ds:SignedInfo><ds:SignatureValue/><ds:KeyInfo><ds:X509Data/></ds:KeyInfo></ds:Signature>
XML
}
answer() { # signature of the response, signature of the assertion
    cat <<XML
<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:unused="urn:unused" ID="_response" Version="2.0" IssueInstant="2026-01-01T12:00:00Z" Destination="https://shop.example.com/login/saml/callback" InResponseTo="_request">
  <saml:Issuer>https://idp.example.com</saml:Issuer>$1
  <samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status>
  <saml:Assertion xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" ID="_assertion" Version="2.0" IssueInstant="2026-01-01T12:00:00Z">
    <saml:Issuer>https://idp.example.com</saml:Issuer>$2
    <saml:Subject>
      <saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">ada@example.com</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><saml:SubjectConfirmationData InResponseTo="_request" Recipient="https://shop.example.com/login/saml/callback" NotOnOrAfter="2026-01-01T12:05:00.123Z"/></saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotBefore="2026-01-01T11:55:00Z" NotOnOrAfter="2026-01-01T12:05:00Z"><saml:AudienceRestriction><saml:Audience>https://shop.example.com/login/saml/metadata</saml:Audience></saml:AudienceRestriction></saml:Conditions>
    <saml:AuthnStatement AuthnInstant="2026-01-01T12:00:00Z"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:Password</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>
    <saml:AttributeStatement>
      <saml:Attribute Name="groups"><saml:AttributeValue xsi:type="xs:string">staff</saml:AttributeValue><saml:AttributeValue xsi:type="xs:string">Køb &amp; salg &lt;1&gt;</saml:AttributeValue></saml:Attribute>
      <saml:Attribute Name="display" FriendlyName='a "quoted" name'><saml:AttributeValue><![CDATA[Ada <Lovelace>]]></saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>
XML
}
sign() { # file, key, id of the element
    xmlsec1 --sign --privkey-pem "$keys/$2.key,$2.pem" \
        --id-attr:ID urn:oasis:names:tc:SAML:2.0:assertion:Assertion \
        --id-attr:ID urn:oasis:names:tc:SAML:2.0:protocol:Response \
        --node-xpath "//*[@ID='$3']/*[local-name()='Signature']" \
        --output "$keys/out" "$1"
    mv "$keys/out" "$1"
}
more="http://www.w3.org/2001/04/xmldsig-more#"
sha256="http://www.w3.org/2001/04/xmlenc#sha256"
answer "" "$(signature _assertion "${more}rsa-sha256" "$sha256")" >assertion.xml
sign assertion.xml rsa _assertion
answer "$(signature _response "${more}rsa-sha512" "http://www.w3.org/2001/04/xmlenc#sha512")" "" >response.xml
sign response.xml rsa _response
answer "$(signature _response "${more}rsa-sha256" "$sha256")" \
    "$(signature _assertion "${more}rsa-sha256" "$sha256")" >both.xml
sign both.xml other _assertion
sign both.xml rsa _response
answer "" "$(signature _assertion "${more}ecdsa-sha256" "$sha256")" >ec.xml
sign ec.xml ec _assertion
answer "" "$(signature _assertion "http://www.w3.org/2000/09/xmldsig#rsa-sha1" "$sha256")" >sha1.xml
sign sha1.xml rsa _assertion
answer "" "$(signature _assertion "${more}rsa-sha256" "$sha256")" >short.xml
sign short.xml short _assertion
answer "" "$(signature _assertion "${more}rsa-sha256" "$sha256")" >stranger.xml
sign stranger.xml other _assertion
