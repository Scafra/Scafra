<?php

namespace App\Http\Requests;

use Illuminate\Foundation\Http\FormRequest;

class NewBookRequest extends FormRequest
{
    public function authorize(): bool
    {
        return $this->user()->role === 'librarian';
    }

    public function rules(): array
    {
        return [
            'title' => ['required', 'string', 'max:200'],
            'author' => ['required', 'string', 'max:100'],
        ];
    }
}
