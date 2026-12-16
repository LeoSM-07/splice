// First-run sign-in: server URL + username/password, plus saved profiles from the core.

import UIKit
import SpliceCore

final class SignInViewController: UIViewController, UITextFieldDelegate {
    var showsCancel: Bool = false

    private let scrollView = UIScrollView()
    private let stack = UIStackView()
    private let profilesStack = UIStackView()
    private let profilesHeading = UILabel()
    private let serverField = PaddedTextField()
    private let usernameField = PaddedTextField()
    private let passwordField = PaddedTextField()
    private let errorLabel = UILabel()
    private let signInButton = UIButton(type: .system)
    private let spinner = UIActivityIndicatorView(style: .medium)
    private var savedProfiles: [ProfileChoice] = []
    private var isWorking = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Theme.bg
        buildUI()
        loadSavedProfiles()
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardChanged(_:)), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardChanged(_:)), name: UIResponder.keyboardWillHideNotification, object: nil)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setNavigationBarHidden(true, animated: animated)
    }

    private func buildUI() {
        if showsCancel {
            let cancel = UIButton(type: .system)
            cancel.setTitle("Cancel", for: .normal)
            cancel.setTitleColor(Theme.secondary, for: .normal)
            cancel.titleLabel?.font = Theme.font(16, .regular)
            cancel.addTarget(self, action: #selector(cancelTapped), for: .touchUpInside)
            cancel.accessibilityLabel = "Cancel"
            cancel.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(cancel)
            NSLayoutConstraint.activate([
                cancel.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
                cancel.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            ])
        }

        scrollView.alwaysBounceVertical = true
        scrollView.keyboardDismissMode = .interactive
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scrollView)
        NSLayoutConstraint.activate([
            scrollView.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            scrollView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scrollView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])

        stack.axis = .vertical
        stack.alignment = .fill
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        scrollView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: scrollView.contentLayoutGuide.topAnchor, constant: 64),
            stack.bottomAnchor.constraint(equalTo: scrollView.contentLayoutGuide.bottomAnchor, constant: -32),
            stack.leadingAnchor.constraint(equalTo: scrollView.frameLayoutGuide.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: scrollView.frameLayoutGuide.trailingAnchor, constant: -24),
        ])

        let wordmark = UILabel()
        wordmark.text = "Splice"
        Theme.styleLabel(wordmark, font: Theme.font(36, .bold, textStyle: .largeTitle))
        stack.addArrangedSubview(wordmark)

        let tagline = UILabel()
        tagline.text = "Sign in to your Jellyfin server"
        Theme.styleLabel(tagline, font: Theme.font(15, .regular, textStyle: .subheadline), color: Theme.secondary, lines: 0)
        stack.addArrangedSubview(tagline)
        stack.setCustomSpacing(36, after: tagline)

        // Saved profiles (from the core's profiles.json).
        Theme.styleLabel(profilesHeading, font: Theme.font(12, .semibold, textStyle: .caption1), color: Theme.secondary)
        profilesHeading.text = "SAVED PROFILES"
        profilesHeading.accessibilityTraits = .header
        stack.addArrangedSubview(profilesHeading)
        profilesStack.axis = .vertical
        profilesStack.spacing = 8
        stack.addArrangedSubview(profilesStack)
        profilesHeading.isHidden = true

        let formHeading = UILabel()
        formHeading.text = "ADD ACCOUNT"
        Theme.styleLabel(formHeading, font: Theme.font(12, .semibold, textStyle: .caption1), color: Theme.secondary)
        formHeading.accessibilityTraits = .header
        stack.addArrangedSubview(formHeading)
        stack.setCustomSpacing(16, after: formHeading)

        configure(field: serverField, placeholder: "Server URL", keyboard: .URL, contentType: .URL)
        configure(field: usernameField, placeholder: "Username", keyboard: .default, contentType: .username)
        configure(field: passwordField, placeholder: "Password", keyboard: .default, contentType: .password)
        passwordField.isSecureTextEntry = true
        serverField.returnKeyType = .next
        usernameField.returnKeyType = .next
        passwordField.returnKeyType = .go
        serverField.tag = 1
        usernameField.tag = 2
        passwordField.tag = 3

        let env = ProcessInfo.processInfo.environment
        serverField.text = env["SPLICE_E2E_SERVER"] ?? env["SPLICE_PREFILL_SERVER"] ?? ""
        usernameField.text = env["SPLICE_E2E_USER"] ?? env["SPLICE_PREFILL_USER"] ?? ""
        passwordField.text = env["SPLICE_E2E_PASS"] ?? env["SPLICE_PREFILL_PASS"] ?? ""

        errorLabel.numberOfLines = 0
        errorLabel.font = Theme.font(14, .regular, textStyle: .footnote)
        errorLabel.textColor = Theme.danger
        errorLabel.isHidden = true
        stack.addArrangedSubview(errorLabel)
        stack.setCustomSpacing(16, after: passwordField)

        signInButton.setTitle("Sign In", for: .normal)
        signInButton.setTitleColor(.white, for: .normal)
        signInButton.titleLabel?.font = Theme.font(16, .medium, textStyle: .headline)
        signInButton.backgroundColor = Theme.accent
        signInButton.layer.cornerRadius = 12
        signInButton.layer.cornerCurve = .continuous
        signInButton.heightAnchor.constraint(equalToConstant: 50).isActive = true
        signInButton.addTarget(self, action: #selector(signInTapped), for: .touchUpInside)
        signInButton.accessibilityLabel = "Sign In"
        stack.addArrangedSubview(signInButton)

        spinner.color = .white
        spinner.hidesWhenStopped = true
        spinner.translatesAutoresizingMaskIntoConstraints = false
        signInButton.addSubview(spinner)
        NSLayoutConstraint.activate([
            spinner.centerYAnchor.constraint(equalTo: signInButton.centerYAnchor),
            spinner.trailingAnchor.constraint(equalTo: signInButton.trailingAnchor, constant: -18),
        ])

        let tap = UITapGestureRecognizer(target: self, action: #selector(dismissKeyboard))
        tap.cancelsTouchesInView = false
        scrollView.addGestureRecognizer(tap)
    }

    private func configure(field: PaddedTextField, placeholder: String, keyboard: UIKeyboardType, contentType: UITextContentType?) {
        field.attributedPlaceholder = NSAttributedString(string: placeholder, attributes: [.foregroundColor: Theme.tertiary])
        field.textColor = Theme.text
        field.tintColor = Theme.accent
        field.font = Theme.font(16, .regular, textStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.backgroundColor = Theme.surface
        field.layer.cornerRadius = 12
        field.layer.cornerCurve = .continuous
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.spellCheckingType = .no
        field.keyboardType = keyboard
        field.textContentType = contentType
        field.keyboardAppearance = .dark
        field.returnKeyType = .done
        field.delegate = self
        field.heightAnchor.constraint(greaterThanOrEqualToConstant: 50).isActive = true
        field.accessibilityLabel = placeholder
        stack.addArrangedSubview(field)
    }

    private func loadSavedProfiles() {
        let choices = AppState.shared.profiles?.allProfiles ?? []
        savedProfiles = choices
        profilesStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        profilesHeading.isHidden = choices.isEmpty
        for (index, choice) in choices.enumerated() {
            let row = ProfileRowView(choice: choice)
            row.tag = index
            row.addTarget(self, action: #selector(profileTapped(_:)), for: .touchUpInside)
            profilesStack.addArrangedSubview(row)
        }
        if let first = AppState.shared.profiles?.servers.first, serverField.text?.isEmpty ?? true {
            serverField.text = first.url
        }
    }

    @objc private func profileTapped(_ sender: ProfileRowView) {
        guard !isWorking, sender.tag < savedProfiles.count else { return }
        let choice = savedProfiles[sender.tag]
        setWorking(true, title: "Signing In…")
        hideError()
        Task { @MainActor in
            do {
                try await AppState.shared.activate(serverUrl: choice.server.url, userId: choice.profile.userId)
            } catch {
                self.setWorking(false, title: "Sign In")
                self.showError((error as? CoreError)?.userMessage ?? error.localizedDescription)
            }
        }
    }

    @objc private func cancelTapped() {
        dismiss(animated: true)
    }

    @objc private func dismissKeyboard() {
        view.endEditing(true)
    }

    @objc private func signInTapped() {
        view.endEditing(true)
        guard !isWorking else { return }
        let server = (serverField.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let user = (usernameField.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let pass = passwordField.text ?? ""
        guard !server.isEmpty else { showError("Enter your Jellyfin server address."); serverField.becomeFirstResponder(); return }
        guard !user.isEmpty else { showError("Enter your username."); usernameField.becomeFirstResponder(); return }
        hideError()
        setWorking(true, title: "Signing In…")
        Task { @MainActor in
            do {
                try await AppState.shared.signIn(serverUrl: server, username: user, password: pass)
                self.setWorking(false, title: "Sign In")
            } catch {
                self.setWorking(false, title: "Sign In")
                self.showError((error as? CoreError)?.userMessage ?? error.localizedDescription)
            }
        }
    }

    private func setWorking(_ working: Bool, title: String) {
        isWorking = working
        signInButton.isEnabled = !working
        signInButton.alpha = working ? 0.7 : 1
        signInButton.setTitle(title, for: .normal)
        if working { spinner.startAnimating() } else { spinner.stopAnimating() }
        serverField.isEnabled = !working
        usernameField.isEnabled = !working
        passwordField.isEnabled = !working
    }

    private func showError(_ message: String) {
        errorLabel.text = message
        errorLabel.isHidden = false
        UIAccessibility.post(notification: .announcement, argument: message)
    }

    private func hideError() {
        errorLabel.isHidden = true
        errorLabel.text = nil
    }

    // MARK: UITextFieldDelegate

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        switch textField {
        case serverField: usernameField.becomeFirstResponder()
        case usernameField: passwordField.becomeFirstResponder()
        default:
            textField.resignFirstResponder()
            signInTapped()
        }
        return true
    }

    @objc private func keyboardChanged(_ note: Notification) {
        guard let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
        let inView = view.convert(frame, from: nil)
        let overlap = max(0, view.bounds.maxY - inView.minY)
        scrollView.contentInset.bottom = overlap
        scrollView.verticalScrollIndicatorInsets.bottom = overlap
    }
}

/// Text field with a comfortable left inset.
final class PaddedTextField: UITextField {
    private let padding = UIEdgeInsets(top: 0, left: 16, bottom: 0, right: 16)

    override func textRect(forBounds bounds: CGRect) -> CGRect {
        bounds.inset(by: padding)
    }

    override func editingRect(forBounds bounds: CGRect) -> CGRect {
        bounds.inset(by: padding)
    }

    override func placeholderRect(forBounds bounds: CGRect) -> CGRect {
        bounds.inset(by: padding)
    }
}

/// One saved profile row on the first-run screen.
final class ProfileRowView: UIControl {
    init(choice: ProfileChoice) {
        super.init(frame: .zero)
        backgroundColor = Theme.surface
        layer.cornerRadius = 12
        layer.cornerCurve = .continuous
        heightAnchor.constraint(greaterThanOrEqualToConstant: 60).isActive = true

        let avatar = UILabel()
        avatar.text = String(choice.profile.name.prefix(1)).uppercased()
        avatar.textAlignment = .center
        avatar.textColor = Theme.text
        avatar.font = UIFont.systemFont(ofSize: 18, weight: .semibold)
        avatar.backgroundColor = Theme.raised
        avatar.layer.cornerRadius = 18
        avatar.clipsToBounds = true
        avatar.translatesAutoresizingMaskIntoConstraints = false

        let name = UILabel()
        name.text = choice.profile.name
        Theme.styleLabel(name, font: Theme.font(16, .regular, textStyle: .body))
        let server = UILabel()
        server.text = "\(choice.server.name) · \(choice.server.url)"
        Theme.styleLabel(server, font: Theme.font(12, .regular, textStyle: .caption1), color: Theme.secondary)

        let chevron = UIImageView(image: UIImage(systemName: "chevron.right", withConfiguration: UIImage.SymbolConfiguration(pointSize: 13, weight: .semibold)))
        chevron.tintColor = Theme.tertiary
        chevron.translatesAutoresizingMaskIntoConstraints = false

        let texts = UIStackView(arrangedSubviews: [name, server])
        texts.axis = .vertical
        texts.spacing = 2
        texts.translatesAutoresizingMaskIntoConstraints = false

        addSubview(avatar)
        addSubview(texts)
        addSubview(chevron)
        NSLayoutConstraint.activate([
            avatar.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            avatar.centerYAnchor.constraint(equalTo: centerYAnchor),
            avatar.widthAnchor.constraint(equalToConstant: 36),
            avatar.heightAnchor.constraint(equalToConstant: 36),
            texts.leadingAnchor.constraint(equalTo: avatar.trailingAnchor, constant: 12),
            texts.centerYAnchor.constraint(equalTo: centerYAnchor),
            texts.trailingAnchor.constraint(lessThanOrEqualTo: chevron.leadingAnchor, constant: -8),
            chevron.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            chevron.centerYAnchor.constraint(equalTo: centerYAnchor),
            topAnchor.constraint(lessThanOrEqualTo: texts.topAnchor, constant: -8),
            bottomAnchor.constraint(greaterThanOrEqualTo: texts.bottomAnchor, constant: 8),
        ])
        isAccessibilityElement = true
        accessibilityTraits = .button
        accessibilityLabel = "\(choice.profile.name), \(choice.server.name)"
        accessibilityHint = "Signs in to this profile"
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { alpha = isHighlighted ? 0.65 : 1 }
    }
}
